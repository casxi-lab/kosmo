//! The layout step: the Cargo workspaces, crates and dependency directions
//! that the layout table `layout.toml` describes, checked on the tracked
//! files without running Cargo.
//!
//! The step reads the table, validates it, and then checks the workspace
//! roots, the members, the form of the manifests, the feature tables of
//! members, which name no external dependency, the direction of every
//! declared internal dependency, the declarations of kalyx, which only the
//! kalyx adapter makes, the dependencies of the control crates, which
//! declare no math crate for the basic controls and reach neither the job
//! layer nor kalyx for the math controls, the repository boundary, the Cargo
//! configuration, pure-core crates, build scripts and procedural macros,
//! versions and publishing, provisional and export crates, the platform
//! boundary of library crates, the paths of `std` that the crates on the
//! device use, the lint attributes of deterministic crates, the literal
//! colours and sizes in the control crates and the calculator,
//! the test clock of test code, the decoding of the display protocol, which
//! does not allocate, the features that turn on call probes and test hooks,
//! the tests that need them and the passes that run these tests, the number
//! of integration tests, the shape of the workspace roots and the workspaces
//! that the other steps cover. It collects every problem and reports them one
//! per line, as `<path>[:<line>]: <message>`, sorted by path, then by line
//! number and then by message. When the table does not parse or is not consistent,
//! only the checks that need no table run: the repository root has no
//! manifest, there is no submodule, no symbolic link leaves the repository,
//! the Cargo configuration and the Clippy configuration.

mod clock;
mod decoding;
mod lints;
mod platform;
mod probe_tests;
mod probes;
mod source;
mod std_paths;
mod tokens;

use std::collections::{BTreeMap, BTreeSet, VecDeque, btree_map};
use std::path::Path;

use proc_macro2::TokenStream;
use serde::Deserialize;
use toml::{Table, Value};

use crate::check::{self, Facts};
use crate::deps::Allowed;
use crate::repo::{self, Entry, Tree};

/// The layout table, at the repository root.
pub const TABLE: &str = "layout.toml";
/// The program crate; every crate has its version.
pub const PROGRAM: &str = "kosmo";
/// The package of the computer algebra library.
const KALYX: &str = "kalyx";
/// The kalyx adapter, the only crate that declares a dependency on kalyx.
const KALYX_ADAPTER: &str = "kosmo-math-kalyx";
/// The host windowing libraries, which only the nested backend declares.
const WINDOW_LIBRARIES: [&str; 2] = ["winit", "softbuffer"];
/// The nested display server backend, the only crate that declares a window
/// library and a leaf that no crate may depend on.
const NESTED_BACKEND: &str = "kosmo-server-host";
/// The display workspace name.
const DISPLAY_WORKSPACE: &str = "display";
/// Text-shaping and vector-rendering crates that no crate in `display/` may
/// depend on, directly or through renaming; trusted presentation blits only
/// pre-generated bitmaps.
const DISPLAY_FORBIDDEN_TEXT_RENDER: [&str; 5] = [
    "kosmo-text",
    "kosmo-render",
    "parley",
    "skrifa",
    "vello_cpu",
];
/// The basic controls, which depend directly on no crate whose name starts
/// with [`MATH_PREFIX`].
const CONTROLS: &str = "kosmo-controls";
/// The prefix of the names of the math crates.
const MATH_PREFIX: &str = "kosmo-math-";
/// The math controls.
const MATH_CONTROLS: &str = "kosmo-math-controls";
/// The crates that reach none of [`UNREACHED`], directly or through other
/// crates, each with what a problem calls it.
const APART: [(&str, &str); 2] = [
    (MATH_CONTROLS, "the math controls"),
    ("kosmo-math-layout", "the layout engine"),
];
/// What the crates of [`APART`] reach neither directly nor through other
/// crates: the job layer, the kalyx adapter and the package kalyx.
const UNREACHED: [&str; 3] = ["kosmo-jobs", KALYX_ADAPTER, KALYX];
/// The prefix of crate names that the directories of crates leave out.
const CRATE_PREFIX: &str = "kosmo-";
/// The only Cargo configuration file.
pub const CARGO_CONFIG: &str = ".cargo/config.toml";
/// The only alias that the Cargo configuration defines.
pub const ALIAS: &str = "xtask";
/// Where the list of workspaces that the format, Clippy and test steps
/// cover is defined.
const COVERAGE_SOURCE: &str = "xtask/src/check.rs";
/// The most integration tests that a workspace may have: 48 and 16 more
/// than when the time budget of the check was last set. Cargo builds and
/// links a binary for each, so they are the share of the budget that grows
/// with every crate; `display/` is only counted.
const MOST_INTEGRATION_TESTS: [(&str, usize); 2] = [("framework", 99 + 48), ("desktop", 33 + 16)];
/// The Clippy lints that the root of every product workspace denies: six
/// lints of the `restriction` group, and the two determinism lints of the
/// `style` group, whose lists the root Clippy configuration holds.
pub const DENIED_LINTS: [&str; 8] = [
    "unwrap_used",
    "expect_used",
    "panic",
    "todo",
    "unimplemented",
    "allow_attributes_without_reason",
    lints::LINTS[0],
    lints::LINTS[1],
];
/// The Clippy groups that hold the denied lints; at a higher priority, a
/// lower level of a group would replace theirs.
const DENIED_GROUPS: [&str; 3] = ["restriction", "style", "all"];

/// The former names of the lints of [`DENIED_LINTS`] that Clippy still
/// accepts, each read as the lint's current name.
const FORMER_LINT_NAMES: [&str; 6] = [
    lints::FORMER_NAMES[0],
    lints::FORMER_NAMES[1],
    "option_unwrap_used",
    "result_unwrap_used",
    "option_expect_used",
    "result_expect_used",
];
/// Keys that no dependency entry has; `package` renames a dependency.
const FORBIDDEN_KEYS: [&str; 7] = [
    "git",
    "branch",
    "tag",
    "rev",
    "registry",
    "registry-index",
    "package",
];
/// The keys that a member may add to a dependency it inherits.
const INHERITED_KEYS: [&str; 3] = ["workspace", "features", "optional"];
/// The dependency tables of a manifest, also found under `[target.*]`.
const DEPENDENCY_KINDS: [&str; 3] = ["dependencies", "dev-dependencies", "build-dependencies"];
/// Target tables with a `path`.
const TARGET_KINDS: [&str; 4] = ["bin", "test", "bench", "example"];
/// The keys of `[package]` that name a file or directory.
const PACKAGE_PATHS: [&str; 3] = ["workspace", "readme", "license-file"];
/// The keys of `[workspace.package]` that name a file.
const WORKSPACE_PACKAGE_PATHS: [&str; 2] = ["readme", "license-file"];
/// The workspaces that each product workspace uses: the directions between
/// the workspaces that the source layout fixes.
const USES: [(&str, &[&str]); 3] = [
    ("display", &[]),
    ("framework", &["display"]),
    ("desktop", &["framework"]),
];
/// The layers of each product workspace, from the lowest, as the source
/// layout fixes them; the direction rules within a workspace follow this
/// order.
const LAYERS: [(&str, &[&str]); 3] = [
    ("display", &["D0", "D1", "D2", "D3", "D4"]),
    ("framework", &["F0", "F1", "F2", "F3", "F4"]),
    ("desktop", &["S0", "S1", "S2"]),
];
/// The layer of the program crate.
const PROGRAM_LAYER: &str = "S2";
/// The layer marks that the source layout fixes: conformance and
/// integration tests are never published, and first-party applications
/// reach other workspaces only through facades.
const FIXED_MARKS: [(&str, &str, Mark); 3] = [
    ("display", "D4", Mark::Unpublished),
    ("framework", "F4", Mark::Unpublished),
    ("desktop", "S1", Mark::FacadeOnly),
];

/// A mark of a layer.
#[derive(Debug, Clone, Copy)]
enum Mark {
    /// `publish = false`.
    Unpublished,
    /// `facade-only = true`.
    FacadeOnly,
}

impl Mark {
    fn holds(self, layer: &Layer) -> bool {
        match self {
            Mark::Unpublished => layer.publish == Some(false),
            Mark::FacadeOnly => layer.facade_only,
        }
    }

    fn text(self) -> &'static str {
        match self {
            Mark::Unpublished => "publish = false",
            Mark::FacadeOnly => "facade-only = true",
        }
    }
}

/// The layout table.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Layout {
    workspaces: Workspaces,
    tools: BTreeMap<String, Tool>,
    #[serde(default)]
    crates: BTreeMap<String, Crate>,
}

/// The three product workspaces.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Workspaces {
    display: Workspace,
    framework: Workspace,
    desktop: Workspace,
}

impl Workspaces {
    fn all(&self) -> [(&'static str, &Workspace); 3] {
        [
            ("display", &self.display),
            ("framework", &self.framework),
            ("desktop", &self.desktop),
        ]
    }
}

/// A product workspace.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Workspace {
    path: String,
    uses: Vec<String>,
    targets: Vec<String>,
    lock_allowlist: String,
    layers: Vec<Layer>,
}

/// A layer of a product workspace.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct Layer {
    id: String,
    #[allow(
        dead_code,
        reason = "the name describes the layer to readers of the table"
    )]
    name: String,
    #[serde(default)]
    publish: Option<bool>,
    #[serde(default)]
    facade_only: bool,
}

/// A workspace of repository tasks.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct Tool {
    path: String,
    targets: Vec<String>,
    lock_allowlist: String,
}

/// A crate and its marks.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Crate {
    pub path: String,
    layer: String,
    pub export: bool,
    pure_core: bool,
    publish: bool,
    #[serde(default)]
    provisional: Option<String>,
    #[serde(default)]
    facade: bool,
    #[serde(default)]
    same_layer: Vec<String>,
    #[serde(default)]
    build_script: bool,
    #[serde(default)]
    proc_macro: bool,
    /// The platform categories of a library crate at the platform boundary;
    /// a library crate without them is a core library.
    #[serde(default)]
    platform: Option<Vec<String>>,
    /// Whether the crate runs only on the host, never on the device.
    #[serde(default)]
    host_only: bool,
    /// The modules in the library root of the crate that run only on the
    /// host.
    #[serde(default)]
    host_only_modules: Vec<String>,
    /// Whether the crate is on the deterministic path, where no lint
    /// attribute turns off the determinism lints.
    #[serde(default)]
    deterministic: bool,
    /// The allowed direct external dependencies, which the deps step
    /// compares with what Cargo resolves.
    #[serde(default)]
    pub external: Vec<Allowed>,
}

/// The problems found so far, without repeats.
type Problems = BTreeSet<String>;

/// What the layout step found.
struct Report {
    /// Every problem, in the order of [`report_order`].
    problems: Vec<String>,
    /// What the step prints and records, when the table parses.
    summary: Option<Summary>,
}

/// What the layout step prints and records.
struct Summary {
    /// The product workspaces with crates.
    workspaces: String,
    /// The crates.
    crates: String,
    /// The number of integration tests of each of these workspaces, as
    /// `<workspace> <number>`.
    integration_tests: String,
    /// The number of paths of `std` that the crates on the device use, when
    /// their table parses.
    std_paths: Option<usize>,
}

/// The layout step.
pub fn run(root: &Path, facts: &mut Facts) -> Result<(), String> {
    let tree = Tree::load(root)?;
    facts.push(("table".to_string(), TABLE.to_string()));
    let report = inspect(
        &tree,
        &check::WORKSPACES,
        &check::PROBE_TEST_TARGETS,
        Some(&std_paths::HOST_ONLY),
    );
    if let Some(summary) = report.summary {
        let Summary {
            workspaces,
            crates,
            integration_tests,
            std_paths,
        } = summary;
        println!("layout: workspaces {workspaces}; crates {crates}");
        println!("layout: integration tests: {integration_tests}");
        facts.push(("workspaces".to_string(), workspaces));
        facts.push(("crates".to_string(), crates));
        facts.push(("integration_tests".to_string(), integration_tests));
        if let Some(paths) = std_paths {
            println!("layout: paths of std on the device: {paths}");
            facts.push(("std_paths".to_string(), paths.to_string()));
        }
    }
    if report.problems.is_empty() {
        Ok(())
    } else {
        Err(report.problems.join("\n"))
    }
}

/// Every layout problem of `tree`, as the tests compare them, when every
/// probe pass runs all the tests of its workspace and no rule tells the
/// device from the host.
#[cfg(test)]
pub fn check(tree: &Tree, covered: &[&str]) -> Vec<String> {
    inspect(tree, covered, &[], None).problems
}

/// What the layout step finds in `tree`. `covered` are the workspace
/// directories in which the format, Clippy and test steps run, and
/// `probe_targets` are the tests of the narrowed probe passes, as
/// `check::PROBE_TEST_TARGETS` lists them. `host_only` are the crates and
/// modules that run only on the host; without them the use of `std` on the
/// device is not checked.
fn inspect(
    tree: &Tree,
    covered: &[&str],
    probe_targets: &[(&str, &[&str])],
    host_only: Option<&std_paths::HostOnly>,
) -> Report {
    let mut problems = Problems::new();
    let layout = match read_table(tree) {
        Ok(layout) => Some(layout),
        Err(problem) => {
            problems.insert(problem);
            None
        }
    };
    let index = layout.as_ref().map(Index::new);
    let summary = index.as_ref().map(|index| {
        let workspaces: Vec<&str> = (0..index.workspaces.len())
            .filter(|&workspace| index.exists(workspace))
            .map(|workspace| index.workspaces[workspace].0)
            .collect();
        let crates: Vec<&str> = index.layout.crates.keys().map(String::as_str).collect();
        let tests: Vec<String> = integration_tests(tree, index)
            .iter()
            .map(|(workspace, tests)| format!("{workspace} {tests}"))
            .collect();
        Summary {
            workspaces: workspaces.join(", "),
            crates: crates.join(", "),
            integration_tests: tests.join(", "),
            std_paths: std_paths::count(tree),
        }
    });
    let index = index.filter(|index| {
        let found = index.validate();
        let valid = found.is_empty();
        problems.extend(found);
        valid
    });
    check_repository(tree, index.as_ref(), &mut problems);
    if let Some(index) = &index {
        check_crates(
            tree,
            index,
            covered,
            probe_targets,
            host_only,
            &mut problems,
        );
    }
    let mut problems: Vec<String> = problems.into_iter().collect();
    problems.sort_by(|a, b| report_order(a).cmp(&report_order(b)));
    Report { problems, summary }
}

/// The order of reported problems: by path, then by line number, a
/// problem without a line first, then by the whole text.
pub fn report_order(problem: &str) -> (&str, Option<usize>, &str) {
    let location = problem
        .split_once(": ")
        .map_or(problem, |(location, _)| location);
    match location.rsplit_once(':') {
        Some((path, line)) if !line.is_empty() && line.bytes().all(|b| b.is_ascii_digit()) => {
            (path, line.parse().ok(), problem)
        }
        _ => (location, None, problem),
    }
}

/// The line of the byte at `offset`, counted from 1.
pub fn line_of(text: &str, offset: usize) -> usize {
    text.get(..offset)
        .map_or(1, |before| before.matches('\n').count() + 1)
}

fn read_table(tree: &Tree) -> Result<Layout, String> {
    let Some(text) = tree.text(TABLE) else {
        return Err(if tree.exists(TABLE) {
            format!("{TABLE}: not a UTF-8 regular file; the layout step reads it")
        } else {
            format!("{TABLE}: missing; the layout step reads it")
        });
    };
    toml::from_str(text).map_err(|error| match error.span() {
        Some(span) => format!("{TABLE}:{}: {}", line_of(text, span.start), error.message()),
        None => format!("{TABLE}: {}", error.message()),
    })
}

/// Where a crate of the table is: its workspace and layer, by index.
#[derive(Debug, Clone, Copy)]
pub struct Place<'a> {
    pub name: &'a str,
    pub krate: &'a Crate,
    pub workspace: usize,
    layer: usize,
}

/// A workspace that the fetch and deps steps cover: a tool workspace, or a
/// product workspace with crates in the table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checked<'a> {
    /// Its directory, relative to the repository root.
    pub dir: &'a str,
    /// Its target platforms, in the order of the table.
    pub targets: &'a [String],
    /// The path of its allowlist.
    pub lock_allowlist: &'a str,
    /// The index of the product workspace; `None` for a tool workspace.
    pub product: Option<usize>,
}

/// The layout table of `tree` for the steps after the layout step: it
/// parses and is consistent, or the layout step reports why not.
pub fn table(tree: &Tree) -> Result<Layout, String> {
    let layout = read_table(tree)?;
    if Index::new(&layout).validate().is_empty() {
        Ok(layout)
    } else {
        Err(format!(
            "{TABLE}: not consistent; the layout step reports why"
        ))
    }
}

/// The table with its layers looked up.
pub struct Index<'a> {
    layout: &'a Layout,
    workspaces: [(&'static str, &'a Workspace); 3],
    /// The workspace and position of each layer; the first one when an
    /// identifier repeats.
    layers: BTreeMap<&'a str, (usize, usize)>,
}

impl<'a> Index<'a> {
    pub fn new(layout: &'a Layout) -> Index<'a> {
        let workspaces = layout.workspaces.all();
        let mut layers = BTreeMap::new();
        for (workspace, (_, entry)) in workspaces.iter().enumerate() {
            for (position, layer) in entry.layers.iter().enumerate() {
                layers
                    .entry(layer.id.as_str())
                    .or_insert((workspace, position));
            }
        }
        Index {
            layout,
            workspaces,
            layers,
        }
    }

    pub fn place(&self, name: &str) -> Option<Place<'a>> {
        let (name, krate) = self.layout.crates.get_key_value(name)?;
        let &(workspace, layer) = self.layers.get(krate.layer.as_str())?;
        Some(Place {
            name,
            krate,
            workspace,
            layer,
        })
    }

    pub fn places(&self) -> impl Iterator<Item = Place<'a>> + '_ {
        self.layout
            .crates
            .keys()
            .filter_map(|name| self.place(name))
    }

    fn layer(&self, place: Place<'a>) -> &'a Layer {
        &self.workspaces[place.workspace].1.layers[place.layer]
    }

    /// Whether the table lists a crate in a layer of `workspace`.
    fn exists(&self, workspace: usize) -> bool {
        self.places().any(|place| place.workspace == workspace)
    }

    fn workspace_at(&self, dir: &str) -> Option<usize> {
        self.workspaces
            .iter()
            .position(|(_, workspace)| workspace.path == dir)
    }

    fn is_tool(&self, dir: &str) -> bool {
        self.layout.tools.values().any(|tool| tool.path == dir)
    }

    /// Whether the dependency `name`, or the package that its entry renames,
    /// is a crate of the table.
    fn names_a_crate(&self, name: &str, entry: &Value) -> bool {
        let package = entry.get("package").and_then(Value::as_str);
        self.layout.crates.contains_key(name)
            || package.is_some_and(|package| self.layout.crates.contains_key(package))
    }

    pub fn crate_at(&self, dir: &str) -> Option<&'a str> {
        self.layout
            .crates
            .iter()
            .find(|(_, krate)| krate.path == dir)
            .map(|(name, _)| name.as_str())
    }

    /// The workspaces that the fetch and deps steps cover: the tools, in
    /// the order of their names, and then the product workspaces with
    /// crates, from `display/` to `desktop/`.
    pub fn checked(&self) -> Vec<Checked<'a>> {
        let tools = self.layout.tools.values().map(|tool| Checked {
            dir: &tool.path,
            targets: &tool.targets,
            lock_allowlist: &tool.lock_allowlist,
            product: None,
        });
        let workspaces = (0..self.workspaces.len())
            .filter(|&workspace| self.exists(workspace))
            .map(|workspace| {
                let entry = self.workspaces[workspace].1;
                Checked {
                    dir: &entry.path,
                    targets: &entry.targets,
                    lock_allowlist: &entry.lock_allowlist,
                    product: Some(workspace),
                }
            });
        tools.chain(workspaces).collect()
    }

    /// The directories of the workspaces that exist and of the tools.
    fn roots(&self) -> Vec<&'a str> {
        let workspaces = (0..self.workspaces.len())
            .filter(|&workspace| self.exists(workspace))
            .map(|workspace| self.workspaces[workspace].1.path.as_str());
        let tools = self.layout.tools.values().map(|tool| tool.path.as_str());
        workspaces.chain(tools).collect()
    }

    /// The directory of the product or tool workspace that holds `path`, if
    /// any.
    fn boundary(&self, path: &str) -> Option<&'a str> {
        let workspaces = self.workspaces.iter().map(|(_, entry)| entry.path.as_str());
        let tools = self.layout.tools.values().map(|tool| tool.path.as_str());
        workspaces
            .chain(tools)
            .find(|dir| !dir.is_empty() && repo::is_within(path, dir))
    }

    /// The problems of the table itself.
    fn validate(&self) -> Vec<String> {
        let mut problems = Vec::new();
        let mut seen = BTreeSet::new();
        // The workspaces whose layers are those of the source layout.
        let mut fixed_layers = BTreeSet::new();
        for (name, workspace) in self.workspaces {
            let mut repeated = false;
            for layer in &workspace.layers {
                if !seen.insert(layer.id.as_str()) {
                    repeated = true;
                    problems.push(format!(
                        "{TABLE}: workspaces.{name}: layer {} is defined twice",
                        layer.id
                    ));
                }
            }
            let fixed = LAYERS
                .iter()
                .find(|(workspace, _)| *workspace == name)
                .map_or(&[][..], |(_, layers)| *layers);
            if workspace
                .layers
                .iter()
                .map(|layer| layer.id.as_str())
                .eq(fixed.iter().copied())
            {
                fixed_layers.insert(name);
            } else if !repeated {
                problems.push(format!(
                    "{TABLE}: workspaces.{name}: the layers must be {}, from the lowest; the source layout fixes the layers and their order",
                    fixed.join(", ")
                ));
            }
            let mut known = true;
            for used in &workspace.uses {
                if !self.workspaces.iter().any(|(other, _)| other == used) {
                    known = false;
                    problems.push(format!(
                        "{TABLE}: workspaces.{name}: uses names the unknown workspace {used}"
                    ));
                }
            }
            let fixed: BTreeSet<&str> = USES
                .iter()
                .filter(|(workspace, _)| *workspace == name)
                .flat_map(|(_, uses)| uses.iter().copied())
                .collect();
            let listed: BTreeSet<&str> = workspace.uses.iter().map(String::as_str).collect();
            if known && listed != fixed {
                let fixed: Vec<String> = fixed.iter().map(|used| format!("\"{used}\"")).collect();
                problems.push(format!(
                    "{TABLE}: workspaces.{name}: uses must be [{}]; the source layout fixes the directions between the workspaces",
                    fixed.join(", ")
                ));
            }
            validate_targets(
                &format!("workspaces.{name}"),
                &workspace.targets,
                &mut problems,
            );
        }
        for (workspace, id, mark) in FIXED_MARKS
            .into_iter()
            .filter(|(workspace, ..)| fixed_layers.contains(workspace))
        {
            let marked = self
                .workspaces
                .iter()
                .filter(|(name, _)| *name == workspace)
                .flat_map(|(_, entry)| &entry.layers)
                .any(|layer| layer.id == id && mark.holds(layer));
            if !marked {
                problems.push(format!(
                    "{TABLE}: workspaces.{workspace}: the source layout requires layer {id} with {}",
                    mark.text()
                ));
            }
        }
        for (name, tool) in &self.layout.tools {
            validate_targets(&format!("tools.{name}"), &tool.targets, &mut problems);
        }
        self.validate_roots(&mut problems);
        let mut paths: BTreeMap<&str, &str> = BTreeMap::new();
        for (name, krate) in &self.layout.crates {
            let at = format!("{TABLE}: crates.{name}");
            if let Some(first) = paths.insert(&krate.path, name) {
                problems.push(format!(
                    "{TABLE}: crates.{first} and crates.{name} share the path {}",
                    krate.path
                ));
            }
            let normalized = is_normalized(&krate.path);
            if !normalized {
                problems.push(format!(
                    "{at}: the path {} is not a normalized path inside the repository",
                    krate.path
                ));
            }
            // A path without a parent directory is never inside a workspace,
            // which is reported below instead.
            let directory = directory_name(name);
            if let Some((parent, last)) = krate.path.rsplit_once('/')
                && normalized
                && last != directory
            {
                let rule = if directory == name {
                    "its name".to_string()
                } else {
                    format!("its name without the prefix {CRATE_PREFIX}")
                };
                problems.push(format!(
                    "{at}: the crate belongs in the directory {parent}/{directory}, {rule}, not {}",
                    krate.path
                ));
            }
            if krate
                .provisional
                .as_ref()
                .is_some_and(|condition| condition.trim().is_empty())
            {
                problems.push(format!("{at}: the provisional condition is empty"));
            }
            if krate.facade && !krate.export {
                problems.push(format!("{at}: a facade must be an export crate"));
            }
            validate_platform(&at, krate, &mut problems);
            let Some(place) = self.place(name) else {
                problems.push(format!("{at}: unknown layer {}", krate.layer));
                continue;
            };
            let (workspace_name, workspace) = self.workspaces[place.workspace];
            if normalized
                && (krate.path == workspace.path || !repo::is_within(&krate.path, &workspace.path))
            {
                problems.push(format!(
                    "{at}: the path {} is not inside the workspace {workspace_name}",
                    krate.path
                ));
            }
            let layer = self.layer(place);
            if name == PROGRAM && layer.id != PROGRAM_LAYER {
                problems.push(format!(
                    "{at}: the program crate {PROGRAM} belongs in layer {PROGRAM_LAYER}, the layer of the program, not {}",
                    layer.id
                ));
            }
            if layer.publish == Some(false) && krate.publish {
                problems.push(format!("{at}: layer {} is never published", layer.id));
            }
            for other in &krate.same_layer {
                if self.place(other).is_none_or(|other| {
                    other.layer != place.layer || other.workspace != place.workspace
                }) {
                    problems.push(format!(
                        "{at}: same-layer lists {other}, which is not a crate of the layer {}",
                        layer.id
                    ));
                }
            }
        }
        problems
    }

    /// The paths of the workspaces and tools: normalized, not the repository
    /// root, not inside one another, each with its `lock-allowlist` inside
    /// it.
    fn validate_roots(&self, problems: &mut Vec<String>) {
        struct TableRoot<'r> {
            key: String,
            label: String,
            path: &'r str,
            lock_allowlist: &'r str,
        }
        let workspaces = self.workspaces.iter().map(|(name, workspace)| TableRoot {
            key: format!("workspaces.{name}"),
            label: format!("the workspace {name}"),
            path: &workspace.path,
            lock_allowlist: &workspace.lock_allowlist,
        });
        let tools = self.layout.tools.iter().map(|(name, tool)| TableRoot {
            key: format!("tools.{name}"),
            label: format!("{}/", tool.path),
            path: &tool.path,
            lock_allowlist: &tool.lock_allowlist,
        });
        let roots: Vec<TableRoot> = workspaces.chain(tools).collect();
        let usable = |root: &TableRoot| !root.path.is_empty() && is_normalized(root.path);
        for (at, root) in roots.iter().enumerate() {
            if root.path.is_empty() {
                problems.push(format!(
                    "{TABLE}: {}: the path of {} is the repository root",
                    root.key, root.label
                ));
                continue;
            }
            if !is_normalized(root.path) {
                problems.push(format!(
                    "{TABLE}: {}: the path {} is not a normalized path inside the repository",
                    root.key, root.path
                ));
                continue;
            }
            if !is_normalized(root.lock_allowlist) {
                problems.push(format!(
                    "{TABLE}: {}: the lock-allowlist {} is not a normalized path inside the repository",
                    root.key, root.lock_allowlist
                ));
            } else if root.lock_allowlist == root.path
                || !repo::is_within(root.lock_allowlist, root.path)
            {
                problems.push(format!(
                    "{TABLE}: {}: the lock-allowlist {} is not inside {}/",
                    root.key, root.lock_allowlist, root.path
                ));
            }
            for other in roots.iter().skip(at + 1).filter(|other| usable(other)) {
                if root.path == other.path {
                    problems.push(format!(
                        "{TABLE}: {}: {} and {} share the path {}",
                        root.key, root.label, other.label, root.path
                    ));
                } else if repo::is_within(root.path, other.path) {
                    problems.push(format!(
                        "{TABLE}: {}: {} lies inside {}",
                        root.key, root.label, other.label
                    ));
                } else if repo::is_within(other.path, root.path) {
                    problems.push(format!(
                        "{TABLE}: {}: {} lies inside {}",
                        other.key, other.label, root.label
                    ));
                }
            }
        }
    }
}

/// The `platform` column of a crate: categories that exist, each once, and
/// none for a pure-core crate, which is always a core library.
fn validate_platform(at: &str, krate: &Crate, problems: &mut Vec<String>) {
    let Some(categories) = &krate.platform else {
        return;
    };
    if krate.pure_core {
        problems.push(format!(
            "{at}: a pure-core crate is a core library and registers no platform category"
        ));
    }
    if categories.is_empty() {
        problems.push(format!(
            "{at}: platform lists no category; a core library leaves it out"
        ));
    }
    let mut seen = BTreeSet::new();
    for category in categories {
        if platform::Category::named(category).is_none() {
            let known: Vec<&str> = platform::Category::ALL
                .iter()
                .map(|known| known.name())
                .collect();
            problems.push(format!(
                "{at}: platform lists the unknown category {category}; the categories are {}",
                known.join(", ")
            ));
        } else if !seen.insert(category) {
            problems.push(format!("{at}: platform lists {category} twice"));
        }
    }
}

/// The name of the directory of the crate `name`, the last part of its path:
/// the name without the prefix `kosmo-`, or the name itself when it does not
/// start with the prefix. Crate names keep the prefix for publishing; their
/// directories need not.
fn directory_name(name: &str) -> &str {
    name.strip_prefix(CRATE_PREFIX).unwrap_or(name)
}

/// Whether `path` is written as the layout step compares paths: relative to
/// the repository root, with `/` between its parts, and without empty parts,
/// `.`, `..` or a trailing `/`. The empty path is the repository root.
fn is_normalized(path: &str) -> bool {
    repo::join("", path).as_deref() == Some(path)
}

/// `relative` joined to the directory `base`, or why the layout step does
/// not accept it: it leaves the repository, as an absolute path always
/// does, or it passes through a tracked symbolic link, which the step does
/// not follow.
fn resolve(tree: &Tree, base: &str, relative: &str) -> Result<String, String> {
    let leaves = || "leaves the repository".to_string();
    if relative.starts_with('/') {
        return Err(leaves());
    }
    if let Some(link) = tree.link_on(base, relative) {
        return Err(format!(
            "passes through the symbolic link {link}, which the layout step does not follow"
        ));
    }
    repo::join(base, relative).ok_or_else(leaves)
}

/// Why `relative`, joined to the directory `base`, does not stay inside
/// `boundary`, or inside the repository, if it does not.
fn escape(tree: &Tree, base: &str, relative: &str, boundary: Option<&str>) -> Option<String> {
    match resolve(tree, base, relative) {
        Err(problem) => Some(problem),
        Ok(resolved) => boundary
            .filter(|dir| !repo::is_within(&resolved, dir))
            .map(|dir| format!("leaves {dir}/")),
    }
}

/// `targets` of the table entry `key` lists at least one target platform,
/// each once.
fn validate_targets(key: &str, targets: &[String], problems: &mut Vec<String>) {
    if targets.is_empty() {
        problems.push(format!("{TABLE}: {key}: targets lists no target platform"));
    }
    let mut seen = BTreeSet::new();
    for target in targets {
        if !seen.insert(target) {
            problems.push(format!("{TABLE}: {key}: targets lists {target} twice"));
        }
    }
}

/// Whether the last part of `path` is `Cargo.toml` in any letter case, as a
/// case-insensitive file system reads it.
pub fn is_manifest(path: &str) -> bool {
    file_name(path).eq_ignore_ascii_case("Cargo.toml")
}

/// The last part of `path`.
pub fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// The checks that need no layout table, and the symbolic links: no
/// manifest at the repository root, no submodule, the Cargo configuration,
/// and symbolic links that stay inside their workspace, or inside the
/// repository when there is no valid table.
fn check_repository(tree: &Tree, index: Option<&Index>, problems: &mut Problems) {
    for (path, entry) in tree.entries() {
        if is_manifest(path) && !path.contains('/') {
            problems.insert(format!(
                "{path}: the repository root has no Cargo.toml; each workspace has its own root"
            ));
        }
        match entry {
            Entry::Submodule => {
                problems.insert(format!("{path}: submodules are not allowed"));
            }
            Entry::Symlink(target) => {
                let boundary = index.and_then(|index| index.boundary(path));
                if let Some(problem) = escape(tree, repo::parent(path), target, boundary) {
                    problems.insert(format!("{path}: the symbolic link to {target} {problem}"));
                }
            }
            Entry::File(_) => {}
        }
    }
    check_cargo_configuration(tree, problems);
    check_clippy_configuration(tree, problems);
}

/// The only Clippy configuration is the regular file `clippy.toml` at the
/// repository root: Clippy reads the nearest one at or above a crate's
/// directory, so another would replace its lists for the crates below it.
fn check_clippy_configuration(tree: &Tree, problems: &mut Problems) {
    for (path, entry) in tree
        .entries()
        .filter(|(path, _)| lints::is_clippy_configuration(path))
    {
        if path != lints::CLIPPY_CONFIG || !matches!(entry, Entry::File(_)) {
            problems.insert(format!(
                "{path}: the only Clippy configuration is {} at the repository root, a regular file",
                lints::CLIPPY_CONFIG
            ));
        }
    }
}

/// Whether `path`, in any letter case, is a `.cargo` entry or a Cargo
/// configuration file in a `.cargo` directory.
fn is_cargo_configuration(path: &str) -> bool {
    let path = path.to_ascii_lowercase();
    let dir = path
        .strip_suffix("/config.toml")
        .or_else(|| path.strip_suffix("/config"))
        .unwrap_or(&path);
    file_name(dir) == ".cargo"
}

fn check_cargo_configuration(tree: &Tree, problems: &mut Problems) {
    for (path, entry) in tree
        .entries()
        .filter(|(path, _)| is_cargo_configuration(path))
    {
        if path != CARGO_CONFIG || !matches!(entry, Entry::File(_)) {
            problems.insert(format!(
                "{path}: the only Cargo configuration is {CARGO_CONFIG}, a regular file"
            ));
            continue;
        }
        let table = match tree.text(path).map(str::parse::<Table>) {
            Some(Ok(table)) => table,
            Some(Err(error)) => {
                problems.insert(format!("{path}: not valid TOML: {}", error.message()));
                continue;
            }
            None => {
                problems.insert(format!("{path}: not UTF-8"));
                continue;
            }
        };
        for key in table.keys().filter(|key| *key != "alias") {
            problems.insert(format!("{path}: may hold only [alias], not [{key}]"));
        }
        match table.get("alias") {
            Some(Value::Table(aliases)) => {
                for alias in aliases.keys().filter(|alias| *alias != ALIAS) {
                    problems.insert(format!(
                        "{path}: may define only the alias {ALIAS}, not {alias}"
                    ));
                }
            }
            Some(_) => {
                problems.insert(format!("{path}: [alias] must be a table"));
            }
            None => {}
        }
    }
}

/// How a root manifest declares a dependency in `[workspace.dependencies]`.
#[derive(Debug, Clone, Copy)]
enum Declared<'a> {
    /// A crate of the layout table.
    Internal(&'a str),
    /// A package from crates.io.
    External,
    /// A declaration with a problem of its own.
    Unusable,
}

/// The root manifest of a product workspace that exists.
struct Root<'a> {
    manifest: String,
    /// Its `[workspace]` table.
    workspace: &'a Table,
    declared: BTreeMap<&'a str, Declared<'a>>,
}

/// A declared dependency of one crate on another crate of the table, or on
/// the package kalyx.
struct Edge<'a> {
    from: &'a str,
    to: &'a str,
    manifest: String,
    kind: String,
    /// Whether it is a dev-dependency, in `[dev-dependencies]` or a
    /// `[target.*]` form of it.
    dev: bool,
}

/// The declared dependencies of the crates that were read.
#[derive(Default)]
struct Dependencies<'a> {
    /// The dependencies on crates of the table.
    edges: Vec<Edge<'a>>,
    /// The entries that name the package kalyx, as edges to it.
    kalyx: Vec<Edge<'a>>,
}

/// The parsed manifests, by path; `None` for one that is not valid TOML.
type Manifests<'a> = BTreeMap<&'a str, Option<Table>>;

fn read_manifests<'a>(tree: &'a Tree, problems: &mut Problems) -> Manifests<'a> {
    let mut manifests = Manifests::new();
    for (path, _) in tree.entries() {
        if !is_manifest(path) || !path.contains('/') {
            continue;
        }
        let table = match tree.text(path).map(str::parse::<Table>) {
            Some(Ok(table)) => Some(table),
            Some(Err(error)) => {
                problems.insert(format!("{path}: not valid TOML: {}", error.message()));
                None
            }
            None => {
                problems.insert(format!("{path}: not a UTF-8 regular file"));
                None
            }
        };
        manifests.insert(path, table);
    }
    manifests
}

/// The checks that need a valid table.
fn check_crates(
    tree: &Tree,
    index: &Index,
    covered: &[&str],
    probe_targets: &[(&str, &[&str])],
    host_only: Option<&std_paths::HostOnly>,
    problems: &mut Problems,
) {
    let manifests = read_manifests(tree, problems);
    check_manifests(index, &manifests, problems);
    check_locks(tree, index, problems);
    let usable: Vec<Option<UsableRoot>> = (0..index.workspaces.len())
        .map(|workspace| workspace_root(index, workspace, &manifests, problems))
        .collect();
    let version = program_version(index, &manifests, &usable, problems);
    let roots: Vec<Option<Root>> = usable
        .into_iter()
        .enumerate()
        .map(|(workspace, root)| {
            root.map(|root| {
                check_shape(&root.manifest, root.table, root.workspace, problems);
                probes::check_root(&root.manifest, root.workspace, problems);
                check_listed_members(
                    tree,
                    index,
                    workspace,
                    &root.manifest,
                    root.workspace,
                    problems,
                );
                declarations(
                    tree,
                    index,
                    workspace,
                    root.manifest,
                    root.workspace,
                    version,
                    problems,
                )
            })
        })
        .collect();
    let mut dependencies = Dependencies::default();
    let mut read = BTreeSet::new();
    for place in index.places() {
        let manifest = format!("{}/Cargo.toml", place.krate.path);
        let (Some(Some(table)), Some(Some(root))) =
            (manifests.get(manifest.as_str()), roots.get(place.workspace))
        else {
            continue;
        };
        read.insert(place.name);
        check_crate(
            tree,
            place,
            table,
            root,
            version,
            &mut dependencies,
            problems,
        );
        if place.krate.deterministic {
            let workspace = repo::parent(&root.manifest);
            check_lowerings(tree, index, place, table, workspace, problems);
        }
    }
    check_edges(index, &dependencies.edges, &read, problems);
    check_apart(&dependencies, problems);
    for (name, tool) in &index.layout.tools {
        check_tool(tree, index, name, tool, &manifests, problems);
    }
    for (path, table) in &manifests {
        if let Some(table) = table {
            check_form(tree, index, path, table, problems);
        }
    }
    check_source_paths(tree, index, problems);
    clock::check(tree, index, problems);
    tokens::check(tree, index, problems);
    decoding::check(tree, index, problems);
    if let Some(host_only) = host_only {
        let edges = &dependencies.edges;
        std_paths::check(tree, index, edges, host_only, problems);
    }
    check_coverage(index, covered, problems);
    check_feature_gated_tests(
        tree,
        index,
        &check::FEATURE_PASSES,
        &check::FEATURE_TEST_TARGETS,
        &check::PROBE_PASSES,
        probe_targets,
        problems,
    );
    probe_tests::check(tree, index, &check::PROBE_PASSES, probe_targets, problems);
    check_integration_tests(&integration_tests(tree, index), problems);
}

/// Every tracked manifest is the root of a workspace that exists, the
/// manifest of a crate of the table or of a tool; every crate of the table
/// has a tracked manifest with its name, which declares no `[workspace]`
/// and no `package.workspace`.
fn check_manifests(index: &Index, manifests: &Manifests, problems: &mut Problems) {
    for (path, table) in manifests {
        let dir = repo::parent(path);
        if file_name(path) == "Cargo.toml" {
            if let Some(workspace) = index.workspace_at(dir) {
                if !index.exists(workspace) {
                    problems.insert(format!(
                        "{path}: the workspace {} has no crate in the layout table, so it has no root manifest yet",
                        index.workspaces[workspace].0
                    ));
                }
                continue;
            }
            if index.is_tool(dir) || index.crate_at(dir).is_some() {
                continue;
            }
        }
        let name = table
            .as_ref()
            .and_then(|table| package_name(table))
            .unwrap_or("this manifest");
        problems.insert(format!("{path}: {name} is not a crate of the layout table"));
    }
    for (name, krate) in &index.layout.crates {
        let manifest = format!("{}/Cargo.toml", krate.path);
        match manifests.get(manifest.as_str()) {
            None => {
                problems.insert(format!(
                    "{manifest}: is not tracked; the layout table lists the crate {name}"
                ));
            }
            Some(Some(table)) => {
                let found = package_name(table);
                if found != Some(name.as_str()) {
                    problems.insert(format!(
                        "{manifest}: the package is named {}, not {name}",
                        found.unwrap_or("nothing")
                    ));
                }
                // The crate belongs to the root of its workspace: a
                // workspace of its own, or another root that it names,
                // would declare dependencies that these checks do not read.
                if table.contains_key("workspace") {
                    problems.insert(format!(
                        "{manifest}: the crate {name} may not declare [workspace]; it is a member of the root of its workspace"
                    ));
                }
                if table
                    .get("package")
                    .is_some_and(|package| package.get("workspace").is_some())
                {
                    problems.insert(format!(
                        "{manifest}: the crate {name} may not set package.workspace; it is a member of the root of its workspace"
                    ));
                }
            }
            Some(None) => {}
        }
    }
}

fn package_name(table: &Table) -> Option<&str> {
    table
        .get("package")
        .and_then(|package| package.get("name"))
        .and_then(Value::as_str)
}

/// Each workspace that exists and each tool has a `Cargo.lock` at its root,
/// and no other directory has one.
fn check_locks(tree: &Tree, index: &Index, problems: &mut Problems) {
    let roots = index.roots();
    for (path, _) in tree.entries() {
        if file_name(path).eq_ignore_ascii_case("Cargo.lock")
            && (file_name(path) != "Cargo.lock" || !roots.contains(&repo::parent(path)))
        {
            problems.insert(format!("{path}: only workspace roots have a Cargo.lock"));
        }
    }
    for root in roots {
        let lock = format!("{root}/Cargo.lock");
        if !tree.exists(&lock) {
            problems.insert(format!("{lock}: missing; each workspace has its own"));
        }
    }
}

/// A root manifest that declares `[workspace]`.
struct UsableRoot<'m> {
    /// Its path.
    manifest: String,
    table: &'m Table,
    /// Its `[workspace]` table.
    workspace: &'m Table,
}

/// The root manifest of `workspace`, when the workspace exists and the root
/// declares `[workspace]`. The crates of a workspace without a usable root
/// are not checked further.
fn workspace_root<'m>(
    index: &Index,
    workspace: usize,
    manifests: &'m Manifests,
    problems: &mut Problems,
) -> Option<UsableRoot<'m>> {
    if !index.exists(workspace) {
        return None;
    }
    let (name, entry) = index.workspaces[workspace];
    let manifest = format!("{}/Cargo.toml", entry.path);
    let table = match manifests.get(manifest.as_str()) {
        None => {
            problems.insert(format!(
                "{manifest}: missing; the workspace {name} has crates in the layout table"
            ));
            return None;
        }
        Some(table) => table.as_ref()?,
    };
    if table.contains_key("package") {
        problems.insert(format!(
            "{manifest}: the workspace root must not declare [package]"
        ));
    }
    let Some(workspace_table) = table.get("workspace").and_then(Value::as_table) else {
        problems.insert(format!(
            "{manifest}: the workspace root must declare [workspace]"
        ));
        return None;
    };
    Some(UsableRoot {
        manifest,
        table,
        workspace: workspace_table,
    })
}

/// The value of `key` in the `[package]` of `table`, read from the
/// `[workspace.package]` of the root when the manifest inherits it.
fn package_field<'t>(table: &'t Table, key: &str, workspace: &'t Table) -> Option<&'t Value> {
    let value = table.get("package")?.get(key)?;
    if value.get("workspace").and_then(Value::as_bool) == Some(true) {
        workspace.get("package")?.get(key)
    } else {
        Some(value)
    }
}

/// The version of the program crate, if the table lists it and its
/// manifest and root can be read. A program crate whose manifest and root
/// can be read but give no version string is a problem: Cargo would take
/// 0.0.0, and no crate could be compared with it.
fn program_version<'m>(
    index: &Index,
    manifests: &'m Manifests,
    roots: &[Option<UsableRoot<'m>>],
    problems: &mut Problems,
) -> Option<&'m str> {
    let Some(place) = index.place(PROGRAM) else {
        problems.insert(format!(
            "{TABLE}: the program crate {PROGRAM} is not in the layout table"
        ));
        return None;
    };
    let manifest = format!("{}/Cargo.toml", place.krate.path);
    let table = manifests.get(manifest.as_str())?.as_ref()?;
    let root = roots.get(place.workspace)?.as_ref()?;
    let version = package_field(table, "version", root.workspace).and_then(Value::as_str);
    if version.is_none() {
        problems.insert(format!(
            "{manifest}: the program crate {PROGRAM} has no version; every crate has the version of {PROGRAM}"
        ));
    }
    version
}

/// Whether `version` is `=` followed by an exact version: three numbers,
/// optionally with a pre-release and build metadata.
pub fn is_exact(version: &str) -> bool {
    let Some(version) = version.strip_prefix('=') else {
        return false;
    };
    let (version, build) = match version.split_once('+') {
        Some((version, build)) => (version, Some(build)),
        None => (version, None),
    };
    let (core, pre) = match version.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (version, None),
    };
    let label = |text: Option<&str>| {
        text.is_none_or(|text| {
            !text.is_empty()
                && text
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
        })
    };
    let numbers: Vec<&str> = core.split('.').collect();
    numbers.len() == 3
        && numbers
            .iter()
            .all(|number| !number.is_empty() && number.chars().all(|c| c.is_ascii_digit()))
        && label(pre)
        && label(build)
}

fn version_of(entry: &Value) -> Option<&str> {
    match entry {
        Value::String(version) => Some(version),
        _ => entry.get("version").and_then(Value::as_str),
    }
}

fn entry_path(entry: &Value) -> Option<&str> {
    entry.get("path").and_then(Value::as_str)
}

pub fn is_krepi(name: &str) -> bool {
    name == "krepi" || name.starts_with("krepi-") || name.starts_with("krepi_")
}

pub const KREPI: &str =
    "kosmo does not depend on krepi: no package is named krepi or starts with krepi- or krepi_";

/// Why a crate other than the kalyx adapter may not declare kalyx.
const ONLY_THE_ADAPTER: &str =
    "declares the package kalyx, which only the kalyx adapter kosmo-math-kalyx may declare";

/// Why the basic controls may not declare a math crate.
const NO_MATH_CRATE: &str = "the basic controls kosmo-controls may not depend directly on a crate whose name starts with kosmo-math-; they reach the versions of kosmo-math-model through kosmo-ui";

/// Why a crate of [`APART`] may not reach the job layer, the kalyx adapter
/// or kalyx, after what the crate is called.
const NOT_REACHED: &str = "may not depend on kosmo-jobs, kosmo-math-kalyx or the package kalyx, directly or through other crates";

/// The package that a dependency entry names, as Cargo reads it. An entry
/// inherited with `workspace = true` names the package of its declaration
/// in `declared`, the `[workspace.dependencies]` of its root: the
/// `package` that the declaration renames, or else the key, and never a
/// `package` of the entry itself, which Cargo ignores. Any other entry
/// names the `package` that it renames, or else its key.
fn named_package<'a>(
    dependency: &'a str,
    entry: &'a Value,
    declared: Option<&'a Table>,
) -> &'a str {
    fn renamed(entry: &Value) -> Option<&str> {
        entry.get("package").and_then(Value::as_str)
    }
    let inherited = entry.get("workspace").and_then(Value::as_bool) == Some(true);
    let package = if inherited {
        declared
            .and_then(|declared| declared.get(dependency))
            .and_then(renamed)
    } else {
        renamed(entry)
    };
    package.unwrap_or(dependency)
}

/// Whether a dependency entry names the package kalyx, as Cargo reads its
/// package.
fn names_kalyx(dependency: &str, entry: &Value, declared: Option<&Table>) -> bool {
    named_package(dependency, entry, declared) == KALYX
}

/// The window library package that a dependency entry names, if any.
fn named_window_library<'a>(
    dependency: &'a str,
    entry: &'a Value,
    declared: Option<&'a Table>,
) -> Option<&'a str> {
    let package = named_package(dependency, entry, declared);
    WINDOW_LIBRARIES.iter().copied().find(|&lib| lib == package)
}

/// Whether `workspace` is the display workspace where text/render crates are forbidden.
fn is_display_workspace(workspace: &str) -> bool {
    workspace == DISPLAY_WORKSPACE
}

/// The text-shaping or vector-rendering package forbidden in `display/` that a
/// dependency entry names, if any.
fn named_display_text_render<'a>(
    dependency: &'a str,
    entry: &'a Value,
    declared: Option<&'a Table>,
) -> Option<&'a str> {
    let package = named_package(dependency, entry, declared);
    DISPLAY_FORBIDDEN_TEXT_RENDER
        .iter()
        .copied()
        .find(|&crate_name| crate_name == package)
}

/// The checks of a dependency entry that apply wherever it is written.
fn check_entry(manifest: &str, kind: &str, name: &str, entry: &Value, problems: &mut Problems) {
    let Some(entry) = entry.as_table() else {
        return;
    };
    for key in FORBIDDEN_KEYS
        .iter()
        .filter(|key| entry.contains_key(**key))
    {
        let rule = match *key {
            "package" => "may not rename a dependency".to_string(),
            key => format!("may not use {key}"),
        };
        problems.insert(format!("{manifest}: {kind} {name}: {rule}"));
    }
    if entry.contains_key("default_features") {
        problems.insert(format!(
            "{manifest}: {kind} {name}: default_features is not allowed; write default-features"
        ));
    }
}

/// The `[workspace.dependencies]` of a root manifest: external packages
/// with an exact version, and paths to crates of the table with the version
/// of the program crate.
fn declarations<'a>(
    tree: &Tree,
    index: &Index<'a>,
    workspace: usize,
    manifest: String,
    workspace_table: &'a Table,
    version: Option<&str>,
    problems: &mut Problems,
) -> Root<'a> {
    let dir = &index.workspaces[workspace].1.path;
    let kind = "[workspace.dependencies]";
    let mut declared = BTreeMap::new();
    let entries = workspace_table
        .get("dependencies")
        .and_then(Value::as_table)
        .into_iter()
        .flatten();
    let is_display = is_display_workspace(index.workspaces[workspace].0);
    for (name, entry) in entries {
        check_entry(&manifest, kind, name, entry, problems);
        if is_krepi(name) {
            problems.insert(format!("{manifest}: {kind} {name}: {KREPI}"));
        }
        if is_display && let Some(forbidden) = named_display_text_render(name, entry, None) {
            problems.insert(format!(
                "{manifest}: {kind} {name}: declares the text or rendering crate {forbidden}, which no crate in workspace {DISPLAY_WORKSPACE} may depend on; trusted presentation blits only pre-generated bitmaps"
            ));
        }
        let dependency = match entry_path(entry) {
            Some(path) => match resolve(tree, dir, path) {
                Err(problem) => {
                    problems.insert(format!(
                        "{manifest}: {kind} {name}: the path {path} {problem}"
                    ));
                    Declared::Unusable
                }
                Ok(target) => match index.crate_at(&target) {
                    None => {
                        problems.insert(format!(
                            "{manifest}: {kind} {name}: the path {path} is not a crate of the layout table"
                        ));
                        Declared::Unusable
                    }
                    Some(krate) => {
                        if let Some(version) = version
                            && version_of(entry) != Some(format!("={version}").as_str())
                        {
                            problems.insert(format!(
                                "{manifest}: {kind} {name}: an internal dependency must have version = \"={version}\""
                            ));
                        }
                        Declared::Internal(krate)
                    }
                },
            },
            None if index.names_a_crate(name, entry) => {
                problems.insert(format!(
                    "{manifest}: {kind} {name}: a crate of the layout table is declared with its path, not from a registry"
                ));
                Declared::Unusable
            }
            None => {
                check_exact(&manifest, kind, name, entry, problems);
                Declared::External
            }
        };
        declared.insert(name.as_str(), dependency);
    }
    Root {
        manifest,
        workspace: workspace_table,
        declared,
    }
}

fn check_exact(manifest: &str, kind: &str, name: &str, entry: &Value, problems: &mut Problems) {
    let version = version_of(entry);
    if !version.is_some_and(is_exact) {
        problems.insert(format!(
            "{manifest}: {kind} {name}: the version must be exact (=x.y.z), not {}",
            version.unwrap_or("missing")
        ));
    }
}

/// The level of a lint as a manifest writes it: a string or a table with a
/// `level`.
fn lint_level(value: &Value) -> Option<&str> {
    match value {
        Value::String(level) => Some(level),
        _ => value.get("level").and_then(Value::as_str),
    }
}

/// The shape of a product workspace root.
fn check_shape(manifest: &str, table: &Table, workspace: &Table, problems: &mut Problems) {
    if workspace.get("resolver").and_then(Value::as_str) != Some("3") {
        problems.insert(format!("{manifest}: [workspace] resolver must be \"3\""));
    }
    for key in ["exclude", "default-members"] {
        if workspace.contains_key(key) {
            problems.insert(format!(
                "{manifest}: the workspace root may not have workspace.{key}"
            ));
        }
    }
    let clippy = workspace.get("lints").and_then(|lints| lints.get("clippy"));
    let level = |lint: &str| {
        clippy
            .and_then(|clippy| clippy.get(lint))
            .and_then(lint_level)
    };
    for lint in DENIED_LINTS {
        if !matches!(level(lint), Some("deny" | "forbid")) {
            problems.insert(format!(
                "{manifest}: [workspace.lints.clippy] {lint} must be \"deny\" or \"forbid\""
            ));
        }
    }
    for group in DENIED_GROUPS {
        if let Some(level @ ("allow" | "warn")) = level(group) {
            problems.insert(format!(
                "{manifest}: [workspace.lints.clippy] {group} may not be \"{level}\"; the group holds the denied lints"
            ));
        }
    }
    // Clippy reads `disallowed-methods` and a former name as the same lint
    // as the name this step checks, so such a key could lower it.
    for key in clippy
        .and_then(Value::as_table)
        .into_iter()
        .flat_map(Table::keys)
    {
        if key.contains('-') || FORMER_LINT_NAMES.contains(&key.as_str()) {
            problems.insert(format!(
                "{manifest}: [workspace.lints.clippy] {key}: lints are written with _ and under their current names; Clippy reads - as _ and a former name as the current one, so the key could set a lint of the table a second time"
            ));
        }
    }
    let profiles = table.get("profile").and_then(Value::as_table);
    let overflow_checks =
        |settings: &Value| settings.get("overflow-checks").and_then(Value::as_bool);
    let release = profiles.and_then(|profiles| profiles.get("release"));
    if release.and_then(overflow_checks) != Some(true) {
        problems.insert(format!(
            "{manifest}: [profile.release] must set overflow-checks = true"
        ));
    }
    for (profile, settings) in profiles.into_iter().flatten() {
        let header = format!("profile.{}", toml_key(profile));
        let mut sections = Vec::new();
        if profile != "release" {
            sections.push((header.clone(), settings));
        }
        let packages = settings.get("package").and_then(Value::as_table);
        for (package, entry) in packages.into_iter().flatten() {
            sections.push((format!("{header}.package.{}", toml_key(package)), entry));
        }
        if let Some(entry) = settings.get("build-override") {
            sections.push((format!("{header}.build-override"), entry));
        }
        for (section, entry) in sections {
            if overflow_checks(entry) == Some(false) {
                problems.insert(format!(
                    "{manifest}: [{section}] may not set overflow-checks = false"
                ));
            }
        }
    }
}

/// `key` as a TOML key in a table header: bare when it may be, quoted
/// otherwise.
fn toml_key(key: &str) -> String {
    if !key.is_empty()
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        key.to_string()
    } else {
        format!("{key:?}")
    }
}

/// `members` lists exactly the crates of the workspace, without patterns.
fn check_listed_members(
    tree: &Tree,
    index: &Index,
    workspace: usize,
    manifest: &str,
    table: &Table,
    problems: &mut Problems,
) {
    let dir = &index.workspaces[workspace].1.path;
    let expected: BTreeSet<&str> = index
        .places()
        .filter(|place| place.workspace == workspace)
        .map(|place| place.krate.path.as_str())
        .collect();
    let listed: Option<Vec<&str>> = table
        .get("members")
        .and_then(Value::as_array)
        .and_then(|members| members.iter().map(Value::as_str).collect());
    if listed
        .iter()
        .flatten()
        .any(|member| member.contains(['*', '?', '[']))
    {
        problems.insert(format!(
            "{manifest}: members may not use patterns; list each crate"
        ));
        return;
    }
    let resolved: Option<BTreeSet<String>> = listed.as_ref().and_then(|listed| {
        listed
            .iter()
            .map(|member| resolve(tree, dir, member).ok())
            .collect()
    });
    let matches = listed.as_ref().map(Vec::len) == Some(expected.len())
        && resolved.is_some_and(|resolved| {
            resolved
                .iter()
                .map(String::as_str)
                .eq(expected.iter().copied())
        });
    if !matches {
        let relative: Vec<&str> = expected
            .iter()
            .map(|path| {
                path.strip_prefix(dir.as_str())
                    .and_then(|rest| rest.strip_prefix('/'))
                    .unwrap_or(path)
            })
            .collect();
        problems.insert(format!(
            "{manifest}: members must be exactly the crates of the workspace in the layout table: {}",
            relative.join(", ")
        ));
    }
}

/// The dependency tables of a manifest with the names that messages give
/// them, `[target.'<cfg>'.<kind>]` included.
fn dependency_tables(table: &Table) -> Vec<(String, &Table)> {
    let mut tables = Vec::new();
    for kind in DEPENDENCY_KINDS {
        if let Some(entries) = table.get(kind).and_then(Value::as_table) {
            tables.push((format!("[{kind}]"), entries));
        }
    }
    let targets = table.get("target").and_then(Value::as_table);
    for (target, entry) in targets.into_iter().flatten() {
        for kind in DEPENDENCY_KINDS {
            if let Some(entries) = entry.get(kind).and_then(Value::as_table) {
                tables.push((format!("[target.'{target}'.{kind}]"), entries));
            }
        }
    }
    tables
}

/// The checks of one crate whose manifest and root are usable: its
/// dependencies, which add edges, name kalyx only in the kalyx adapter and
/// name no math crate in the basic controls, and what its marks require.
fn check_crate<'a>(
    tree: &Tree,
    place: Place<'a>,
    table: &Table,
    root: &Root<'a>,
    version: Option<&str>,
    dependencies: &mut Dependencies<'a>,
    problems: &mut Problems,
) {
    let (name, krate) = (place.name, place.krate);
    let manifest = format!("{}/Cargo.toml", krate.path);
    let manifest = manifest.as_str();
    if table
        .get("lints")
        .and_then(|lints| lints.get("workspace"))
        .and_then(Value::as_bool)
        != Some(true)
    {
        problems.insert(format!("{manifest}: must set [lints] workspace = true"));
    }
    let mut externals = Vec::new();
    let declared = root.workspace.get("dependencies").and_then(Value::as_table);
    for (kind, entries) in dependency_tables(table) {
        let dev = kind.ends_with("dev-dependencies]");
        for (dependency, entry) in entries {
            check_entry(manifest, &kind, dependency, entry, problems);
            if names_kalyx(dependency, entry, declared) {
                if name != KALYX_ADAPTER {
                    problems.insert(format!(
                        "{manifest}: {kind} {dependency}: {ONLY_THE_ADAPTER}"
                    ));
                }
                dependencies.kalyx.push(Edge {
                    from: name,
                    to: KALYX,
                    manifest: manifest.to_string(),
                    kind: kind.clone(),
                    dev,
                });
            }
            if let Some(window_lib) = named_window_library(dependency, entry, declared)
                && name != NESTED_BACKEND
            {
                problems.insert(format!(
                    "{manifest}: {kind} {dependency}: declares the window library {window_lib}, which only the nested backend {NESTED_BACKEND} may declare"
                ));
            }
            if is_display_workspace(repo::parent(&root.manifest))
                && let Some(forbidden) = named_display_text_render(dependency, entry, declared)
            {
                problems.insert(format!(
                    "{manifest}: {kind} {dependency}: declares the text or rendering crate {forbidden}, which no crate in workspace {DISPLAY_WORKSPACE} may depend on; trusted presentation blits only pre-generated bitmaps"
                ));
            }
            if name == CONTROLS
                && named_package(dependency, entry, declared).starts_with(MATH_PREFIX)
            {
                problems.insert(format!("{manifest}: {kind} {dependency}: {NO_MATH_CRATE}"));
            }
            if entry.get("workspace").and_then(Value::as_bool) != Some(true) {
                problems.insert(format!(
                    "{manifest}: {kind} {dependency}: must be inherited with workspace = true from the workspace root"
                ));
                if is_krepi(dependency) {
                    problems.insert(format!("{manifest}: {kind} {dependency}: {KREPI}"));
                }
                if let Some(path) = entry_path(entry)
                    && let Err(problem) = resolve(tree, &krate.path, path)
                {
                    problems.insert(format!(
                        "{manifest}: {kind} {dependency}: the path {path} {problem}"
                    ));
                }
                continue;
            }
            let extra = entry
                .as_table()
                .into_iter()
                .flat_map(Table::keys)
                .filter(|key| {
                    !INHERITED_KEYS.contains(&key.as_str())
                        && !FORBIDDEN_KEYS.contains(&key.as_str())
                        && *key != "default_features"
                });
            for key in extra {
                problems.insert(format!(
                    "{manifest}: {kind} {dependency}: an inherited dependency may add only features and optional, not {key}"
                ));
            }
            match root.declared.get(dependency.as_str()) {
                None => {
                    problems.insert(format!(
                        "{manifest}: {kind} {dependency}: {} does not declare it",
                        root.manifest
                    ));
                }
                Some(Declared::Internal(target)) => dependencies.edges.push(Edge {
                    from: name,
                    to: target,
                    manifest: manifest.to_string(),
                    kind: kind.clone(),
                    dev,
                }),
                Some(Declared::External) => externals.push((kind.clone(), dependency.as_str())),
                Some(Declared::Unusable) => {}
            }
        }
    }
    for (kind, dependency) in &externals {
        if krate.pure_core {
            problems.insert(format!(
                "{manifest}: {kind} {dependency}: the pure-core crate {name} may not have external dependencies"
            ));
        } else if krate.export {
            problems.insert(format!(
                "{manifest}: {kind} {dependency}: the export crate {name} may not have external dependencies"
            ));
        }
    }
    check_feature_table(manifest, table, &externals, problems);
    probes::check_crate(manifest, name, table, problems);
    check_test_targets(manifest, name, table, problems);
    check_build_scripts(tree, place, manifest, table, problems);
    if krate.pure_core {
        check_pure_sources(tree, place, repo::parent(&root.manifest), table, problems);
    }
    check_platform(tree, place, manifest, table, problems);
    check_unsafe_code(tree, place, table, problems);
    if lints::DETERMINISTIC.contains(&name) && !krate.deterministic {
        problems.insert(format!(
            "{TABLE}: crates.{name}: must set deterministic = true; the architecture puts it on the deterministic path"
        ));
    }
    if let Some(version) = version {
        match package_field(table, "version", root.workspace).and_then(Value::as_str) {
            Some(own) if own == version => {}
            Some(own) => {
                problems.insert(format!(
                    "{manifest}: the version {own} differs from {version} of {PROGRAM}"
                ));
            }
            None => {
                problems.insert(format!(
                    "{manifest}: has no version; it must be {version}, the version of {PROGRAM}"
                ));
            }
        }
    }
    let publishes = match package_field(table, "publish", root.workspace) {
        Some(Value::Boolean(publish)) => *publish,
        Some(Value::Array(registries)) => !registries.is_empty(),
        _ => true,
    };
    if !krate.publish && publishes {
        problems.insert(format!(
            "{manifest}: publish must be false, as the layout table marks the crate"
        ));
    }
    if krate.publish && !publishes {
        problems.insert(format!(
            "{manifest}: publish may not be false; the layout table marks the crate publishable"
        ));
    }
}

/// Explicit allowlist of `[[test]]` targets permitted to gate compilation
/// behind `required-features`, as `(crate_name, test_name, required_features)`.
/// Only the offline trusted-asset generator in `kosmo-text` is permitted so
/// ordinary workspace tests never silently skip integration tests.
pub const ALLOWED_TEST_REQUIRED_FEATURES: [(&str, &str, &[&str]); 1] =
    [("kosmo-text", "trusted_assets", &["trusted-asset-gen"])];

/// The targets of a manifest. Each `[[test]]` is the file under `tests/`
/// that has its name, where Cargo and this step find integration tests, and
/// has no `required-features` outside the allowlist. No other target needs
/// call probes, since a narrowed probe pass runs none of its unit tests, and
/// no example or benchmark has tests, since the parts of a split test command
/// run none of them.
fn check_test_targets(manifest: &str, name: &str, table: &Table, problems: &mut Problems) {
    for kind in ["bin", "example", "bench"] {
        let targets = table.get(kind).and_then(Value::as_array);
        for target in targets.into_iter().flatten().filter_map(Value::as_table) {
            let has_tests = target.get("test").and_then(Value::as_bool) == Some(true);
            if has_tests && kind != "bin" {
                let target = target.get("name").and_then(Value::as_str);
                problems.insert(format!(
                    "{manifest}: [[{kind}]] {}: test may not be true, since the parts of a split test command run no tests of an example or a benchmark",
                    target.unwrap_or("<unnamed>")
                ));
            }
            let needs_probes = target
                .get("required-features")
                .and_then(Value::as_array)
                .is_some_and(|features| {
                    // Also the feature of a dependency, `<crate>/<feature>`.
                    features
                        .iter()
                        .filter_map(Value::as_str)
                        .any(|feature| feature.rsplit('/').next() == Some(probe_tests::FEATURE))
                });
            if needs_probes {
                let target = target.get("name").and_then(Value::as_str);
                problems.insert(format!(
                    "{manifest}: [[{kind}]] {}: required-features may not name {}, since a probe pass that runs only listed integration tests runs none of its tests",
                    target.unwrap_or("<unnamed>"),
                    probe_tests::FEATURE
                ));
            }
        }
    }
    let Some(tests) = table.get("test").and_then(Value::as_array) else {
        return;
    };
    for entry in tests {
        let Some(entry) = entry.as_table() else {
            continue;
        };
        if let Some(path) = entry.get("path").and_then(Value::as_str) {
            let target = integration_test_target(path, "tests/");
            if target.is_none() || target != entry.get("name").and_then(Value::as_str) {
                problems.insert(format!(
                    "{manifest}: [[test]] {path}: an integration test is the file tests/<name>.rs or tests/<name>/main.rs of its name"
                ));
            }
        }
        let Some(req) = entry.get("required-features").and_then(Value::as_array) else {
            continue;
        };
        let test_name = entry
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("<unnamed>");
        let features: Vec<&str> = req.iter().filter_map(Value::as_str).collect();
        let allowed = ALLOWED_TEST_REQUIRED_FEATURES
            .iter()
            .any(|(krate, target, feats)| {
                *krate == name && *target == test_name && features.as_slice() == *feats
            });
        if !allowed {
            problems.insert(format!(
                "{manifest}: [[test]] {test_name}: required-features ({}) is not on the layout allowlist",
                features.join(", ")
            ));
        }
    }
}

/// The feature table of a member names no external dependency of the
/// member, one of `externals`: neither `<dependency>/<feature>` nor
/// `<dependency>?/<feature>`, which turn on a feature of it, nor
/// `dep:<dependency>`, which turns it on, nor a bare `<dependency>` that is
/// not a feature of the member, which turns on an optional dependency as
/// `dep:` does. So the features of external packages come only from
/// declarations, which the allow entries of the deps step compare; a
/// feature that the resolved features of a package already list would not
/// change them when a member turned it on.
fn check_feature_table(
    manifest: &str,
    table: &Table,
    externals: &[(String, &str)],
    problems: &mut Problems,
) {
    let Some(features) = table.get("features").and_then(Value::as_table) else {
        return;
    };
    for (feature, values) in features {
        let values = values.as_array().into_iter().flatten();
        for value in values.filter_map(Value::as_str) {
            let named = if let Some(dependency) = value.strip_prefix("dep:") {
                Some(dependency)
            } else if let Some((dependency, _)) = value.split_once('/') {
                Some(dependency.trim_end_matches('?'))
            } else {
                (!features.contains_key(value)).then_some(value)
            };
            let Some(dependency) =
                named.filter(|named| externals.iter().any(|(_, external)| external == named))
            else {
                continue;
            };
            problems.insert(format!(
                "{manifest}: the feature {feature} names the external dependency {dependency} in {value}; features of a member name only crates of the layout table, so that the features of external packages come only from declarations, which the allow entries compare"
            ));
        }
    }
}

/// Build scripts and procedural-macro libraries only where the table
/// allows them; pure-core crates have no build script.
fn check_build_scripts(
    tree: &Tree,
    place: Place,
    manifest: &str,
    table: &Table,
    problems: &mut Problems,
) {
    let (name, krate) = (place.name, place.krate);
    let has_build_script = has_build_script(tree, &krate.path, table);
    if has_build_script && krate.pure_core {
        problems.insert(format!(
            "{manifest}: the pure-core crate {name} may not have a build script"
        ));
    } else if has_build_script && krate.deterministic {
        // A build script could point Clippy at another configuration for
        // the crate's compilation, through `cargo::rustc-env`.
        problems.insert(format!(
            "{manifest}: the deterministic crate {name} may not have a build script"
        ));
    } else if has_build_script && !krate.build_script {
        problems.insert(format!(
            "{manifest}: the crate {name} has a build script, which the layout table does not allow"
        ));
    }
    if krate.build_script && !has_build_script {
        problems.insert(format!(
            "{manifest}: the crate {name} is marked build-script but has no build script"
        ));
    }
    let proc_macro = is_proc_macro(table);
    if proc_macro && !krate.proc_macro {
        problems.insert(format!(
            "{manifest}: the crate {name} is a procedural-macro library, which the layout table does not allow"
        ));
    }
    if krate.proc_macro && !proc_macro {
        problems.insert(format!(
            "{manifest}: the crate {name} is marked proc-macro but is not a procedural-macro library"
        ));
    }
}

/// Whether the package in `dir` with the manifest `table` has a build
/// script: `package.build` names a file, or `build.rs` is tracked and
/// `build` is not `false`.
fn has_build_script(tree: &Tree, dir: &str, table: &Table) -> bool {
    match table
        .get("package")
        .and_then(|package| package.get("build"))
    {
        Some(Value::String(_)) => true,
        Some(Value::Boolean(false)) => false,
        _ => tree.exists(&format!("{dir}/build.rs")),
    }
}

/// Whether the manifest `table` makes its library a procedural-macro
/// library, with `proc-macro = true` or with `proc-macro` in `crate-type`.
fn is_proc_macro(table: &Table) -> bool {
    let lib = table.get("lib");
    let flag = lib
        .and_then(|lib| lib.get("proc-macro"))
        .and_then(Value::as_bool);
    let crate_types = lib
        .and_then(|lib| lib.get("crate-type"))
        .and_then(Value::as_array);
    flag == Some(true)
        || crate_types
            .into_iter()
            .flatten()
            .any(|kind| kind.as_str() == Some("proc-macro"))
}

/// Whether `path` is a `.rs` file under `dir`.
fn is_rust_under(path: &str, dir: &str) -> bool {
    path != dir && repo::is_within(path, dir) && path.ends_with(".rs")
}

/// The sources of a pure-core crate: everything under `src/` is a regular
/// file; its library root and every file that `include!` or `#[path]`
/// brings in are `.rs` files under `src/`; the crate attributes of the
/// library root; and no interior mutability or `extern crate std` outside
/// tests in any file under `src/`. A path that leaves the workspace or
/// passes through a symbolic link is reported by the repository boundary
/// instead.
fn check_pure_sources(
    tree: &Tree,
    place: Place,
    workspace: &str,
    table: &Table,
    problems: &mut Problems,
) {
    let (name, krate) = (place.name, place.krate);
    let src = format!("{}/src", krate.path);
    for (path, entry) in tree.entries() {
        if matches!(entry, Entry::Symlink(_)) && repo::is_within(path, &src) {
            problems.insert(format!(
                "{path}: the pure-core crate {name} keeps its sources under {src}/ as regular files, not symbolic links"
            ));
        }
    }
    let root = table
        .get("lib")
        .and_then(|lib| lib.get("path"))
        .and_then(Value::as_str)
        .unwrap_or("src/lib.rs");
    if let Ok(lib) = resolve(tree, &krate.path, root)
        && repo::is_within(&lib, workspace)
    {
        if !is_rust_under(&lib, &src) {
            problems.insert(format!(
                "{}/Cargo.toml: the library root {lib} of the pure-core crate {name} is not a .rs file under {src}/",
                krate.path
            ));
        }
        match (tree.entry(&lib), tree.text(&lib)) {
            // Reported as a symbolic link under `src/`, or as a root
            // outside it.
            (Some(Entry::Symlink(_)), _) => {}
            (None, _) => {
                problems.insert(format!(
                    "{lib}: missing; the pure-core crate {name} is a library with this root"
                ));
            }
            (Some(_), None) => {
                problems.insert(format!(
                    "{lib}: not a UTF-8 regular file; it is the library root of the pure-core crate {name}"
                ));
            }
            (_, Some(text)) => match source::crate_attributes(text) {
                Err(error) => {
                    problems.insert(format!("{lib}: does not parse: {error}"));
                }
                Ok(attributes) => {
                    if !attributes.no_std {
                        problems.insert(format!(
                            "{lib}: the pure-core crate {name} must have an unconditional #![no_std]"
                        ));
                    }
                    if !attributes.forbids_unsafe_code {
                        problems.insert(format!(
                            "{lib}: the pure-core crate {name} must have #![forbid(unsafe_code)]"
                        ));
                    }
                }
            },
        }
    }
    for (path, text) in tree.texts().filter(|(path, _)| is_rust_under(path, &src)) {
        let (stream, paths) = match read_rust(path, text) {
            Ok(read) => read,
            Err(problem) => {
                problems.insert(problem);
                continue;
            }
        };
        let mut found = BTreeMap::new();
        source::interior_mutability(stream.clone(), &mut found);
        for (line, names) in found {
            problems.insert(format!(
                "{path}:{line}: the pure-core crate {name} may not use {}",
                names.join(", ")
            ));
        }
        let mut lines = Vec::new();
        source::extern_std(stream, &mut lines);
        for line in lines {
            problems.insert(format!(
                "{path}:{line}: the pure-core crate {name} may not use extern crate std outside #[cfg(test)]; the attribute stands directly on the extern crate item"
            ));
        }
        for found in &paths {
            if brings_in_from_outside(tree, path, found, &src, &[], workspace) {
                problems.insert(format!(
                    "{path}:{}: the pure-core crate {name} brings in Rust code only from .rs files under {src}/, not {}",
                    found.line, found.path
                ));
            }
        }
    }
}

/// Whether the literal path `found` of the Rust file `path` may name,
/// inside `workspace`, what a crate that keeps its code under `code` does
/// not bring in: for Rust code, anything but a `.rs` file under `code` or
/// under a directory of `shared`; for the modules declared inside an inline
/// module, which are read from its directory, a directory outside `code`. A
/// file of data may be anywhere. A path that leaves the workspace or passes
/// through a symbolic link is reported by the repository boundary instead.
fn brings_in_from_outside(
    tree: &Tree,
    path: &str,
    found: &source::SourcePath,
    code: &str,
    shared: &[String],
    workspace: &str,
) -> bool {
    let allowed = |resolved: &str| match found.kind {
        source::Kind::Code | source::Kind::Module => {
            is_rust_under(resolved, code) || shared.iter().any(|dir| is_rust_under(resolved, dir))
        }
        source::Kind::Directory => repo::is_within(resolved, code),
        source::Kind::Data => true,
    };
    found.candidates.iter().any(|candidate| {
        resolve(tree, repo::parent(path), candidate)
            .is_ok_and(|resolved| repo::is_within(&resolved, workspace) && !allowed(&resolved))
    })
}

/// Whether the package in `dir` with the manifest `table` has a library
/// target: a `[lib]` table, or a tracked `src/lib.rs` that `autolib` does
/// not turn off.
fn has_library(tree: &Tree, dir: &str, table: &Table) -> bool {
    let autolib = table
        .get("package")
        .and_then(|package| package.get("autolib"))
        .and_then(Value::as_bool);
    table.contains_key("lib")
        || (autolib != Some(false) && tree.exists(&format!("{dir}/src/lib.rs")))
}

/// Host-transport boundary crates and the specific `src/` modules permitted
/// to use `unsafe_code`.
const UNSAFE_BOUNDARY_CRATES: [(&str, &[&str]); 2] = [
    ("kosmo-client", &["framework/client/src/host_sys.rs"]),
    (
        "kosmo-server-headless",
        &[
            "display/server-headless/src/host_mmap.rs",
            "display/server-headless/src/host_copy.rs",
        ],
    ),
];

/// Binary target paths of `table` under `dir`: explicit `[[bin]]` entries,
/// or `src/main.rs` when `autobins` is not `false` and `src/main.rs` exists.
fn binary_roots(tree: &Tree, dir: &str, table: &Table) -> Vec<String> {
    let mut roots = Vec::new();
    if let Some(bins) = table.get("bin").and_then(Value::as_array) {
        for bin in bins {
            let rel = bin
                .get("path")
                .and_then(Value::as_str)
                .unwrap_or("src/main.rs");
            if let Ok(resolved) = resolve(tree, dir, rel) {
                roots.push(resolved);
            }
        }
        return roots;
    }
    let autobins = table
        .get("package")
        .and_then(|package| package.get("autobins"))
        .and_then(Value::as_bool);
    if autobins != Some(false) {
        let main = format!("{dir}/src/main.rs");
        if tree.exists(&main) {
            roots.push(main);
        }
    }
    roots
}

/// Checks `#![forbid(unsafe_code)]` on normal crates, `#![deny(unsafe_code)]`
/// plus module-scoped unsafe confinement on host-transport boundary crates, and
/// rejects `unsafe` or `allow(unsafe_code)` in integration tests (`tests/`).
fn check_unsafe_code(tree: &Tree, place: Place, table: &Table, problems: &mut Problems) {
    let (name, krate) = (place.name, place.krate);
    let allowed_modules = UNSAFE_BOUNDARY_CRATES
        .iter()
        .find(|(boundary, _)| *boundary == name)
        .map(|(_, modules)| *modules);

    let lib_root = if has_library(tree, &krate.path, table) {
        let rel = table
            .get("lib")
            .and_then(|lib| lib.get("path"))
            .and_then(Value::as_str)
            .unwrap_or("src/lib.rs");
        resolve(tree, &krate.path, rel).ok()
    } else {
        None
    };

    if let Some(allowed) = allowed_modules {
        if let Some(lib) = &lib_root
            && let Some(text) = tree.text(lib)
            && let Ok(attributes) = source::crate_attributes(text)
            && !attributes.denies_unsafe_code
        {
            problems.insert(format!(
                "{lib}: the host-transport crate {name} must have #![deny(unsafe_code)]"
            ));
        }
        for bin in binary_roots(tree, &krate.path, table) {
            if let Some(text) = tree.text(&bin)
                && let Ok(attributes) = source::crate_attributes(text)
                && !attributes.forbids_unsafe_code
            {
                problems.insert(format!(
                    "{bin}: the binary root of {name} must have #![forbid(unsafe_code)]"
                ));
            }
        }
        let src = format!("{}/src", krate.path);
        let tests_dir = format!("{}/tests", krate.path);
        scan_unsafe_under(
            tree,
            &[src.as_str(), tests_dir.as_str()],
            allowed,
            &format!("only the host-transport modules of {name} may use"),
            problems,
        );
        return;
    }

    if !krate.pure_core
        && let Some(lib) = &lib_root
        && let Some(text) = tree.text(lib)
        && let Ok(attributes) = source::crate_attributes(text)
        && !attributes.forbids_unsafe_code
    {
        problems.insert(format!(
            "{lib}: the crate {name} must have #![forbid(unsafe_code)]"
        ));
    }
    for bin in binary_roots(tree, &krate.path, table) {
        if let Some(text) = tree.text(&bin)
            && let Ok(attributes) = source::crate_attributes(text)
            && !attributes.forbids_unsafe_code
        {
            problems.insert(format!(
                "{bin}: the binary root of {name} must have #![forbid(unsafe_code)]"
            ));
        }
    }
    let tests_dir = format!("{}/tests", krate.path);
    scan_unsafe_under(
        tree,
        &[tests_dir.as_str()],
        &[],
        &format!("integration tests of {name} may not use"),
        problems,
    );
}

fn scan_unsafe_under(
    tree: &Tree,
    dirs: &[&str],
    allowed: &[&str],
    reason: &str,
    problems: &mut Problems,
) {
    for (path, text) in tree
        .texts()
        .filter(|(path, _)| dirs.iter().any(|dir| is_rust_under(path, dir)))
    {
        if allowed.contains(&path) {
            continue;
        }
        let Ok(stream) = source::tokens(text) else {
            continue;
        };
        let mut found = Vec::new();
        source::unsafe_uses(stream, &mut found);
        for (line, kind) in found {
            problems.insert(format!("{path}:{line}: {reason} {kind}"));
        }
    }
}

/// The platform boundary of a library crate: no Rust file under its `src/`
/// uses a forbidden path, macro or type that its platform categories do
/// not allow; a crate without a library target registers no category. A
/// UTF-8 file whose tokens cannot be read is reported by the repository
/// boundary instead; the compiler rejects a file that is not UTF-8.
fn check_platform(
    tree: &Tree,
    place: Place,
    manifest: &str,
    table: &Table,
    problems: &mut Problems,
) {
    let (name, krate) = (place.name, place.krate);
    if !has_library(tree, &krate.path, table) {
        if krate.platform.is_some() {
            problems.insert(format!(
                "{manifest}: the crate {name} lists platform categories but has no library target; only a library crate registers them"
            ));
        }
        return;
    }
    let categories: Vec<platform::Category> = krate
        .platform
        .iter()
        .flatten()
        .filter_map(|category| platform::Category::named(category))
        .collect();
    let src = format!("{}/src", krate.path);
    for (path, text) in tree.texts().filter(|(path, _)| is_rust_under(path, &src)) {
        let Ok(stream) = source::tokens(text) else {
            continue;
        };
        for hit in platform::scan(stream, &categories) {
            problems.insert(platform_problem(place, path, &hit));
        }
    }
}

/// The problem of the forbidden item `hit` in the file `path` of the library
/// crate `place`.
fn platform_problem(place: Place, path: &str, hit: &platform::Hit) -> String {
    let registered = place.krate.platform.as_deref().unwrap_or_default();
    let who = if registered.is_empty() {
        format!("the core library {}", place.name)
    } else {
        format!(
            "the crate {}, registered for {},",
            place.name,
            registered.join(", ")
        )
    };
    let allowed_by = match hit.categories {
        [] => "no platform category allows it".to_string(),
        [category] => format!(
            "only a crate registered for the platform category {} may",
            category.name()
        ),
        categories => {
            let names: Vec<&str> = categories.iter().map(|c| c.name()).collect();
            format!(
                "only a crate registered for one of the platform categories {} may",
                names.join(", ")
            )
        }
    };
    format!(
        "{path}:{}: {who} may not use {}; {allowed_by}",
        hit.line, hit.item
    )
}

/// The lint attributes of a crate on the deterministic path: no Rust file
/// of the crate, in any target, lowers a determinism lint, except one
/// unconditional `#![allow(...)]` or `#![expect(...)]` of
/// `clippy::disallowed_methods` at the start of the wrapper module, which
/// declares no module in another file and includes no file, so that the
/// attribute covers that file only. So that the files read are, within the
/// limits that CONTRIBUTING states for macros, all the files that the crate
/// compiles, everything in the crate's directory is a
/// regular file, the roots of the targets that its manifest `table` names
/// are `.rs` files under it, and `include!` and `#[path]` bring in only
/// `.rs` files under it and, from its tests, files that tests of other
/// crates on the path share, which [`shared_tests`] gives and which the
/// check of their own crate reads. A file whose tokens cannot be read, and
/// a path that leaves `workspace`, the crate's workspace, or passes through
/// a symbolic link, are reported by the repository boundary instead.
fn check_lowerings(
    tree: &Tree,
    index: &Index,
    place: Place,
    table: &Table,
    workspace: &str,
    problems: &mut Problems,
) {
    let (name, krate) = (place.name, place.krate);
    let manifest = format!("{}/Cargo.toml", krate.path);
    for target in target_paths(table) {
        if let Ok(resolved) = resolve(tree, &krate.path, target)
            && !is_rust_under(&resolved, &krate.path)
        {
            problems.insert(format!(
                "{manifest}: the deterministic crate {name} has the roots of its targets in .rs files under {}/, not {target}",
                krate.path
            ));
        }
    }
    for (path, entry) in tree.entries() {
        if matches!(entry, Entry::Symlink(_)) && repo::is_within(path, &krate.path) {
            problems.insert(format!(
                "{path}: the deterministic crate {name} keeps its files under {}/ as regular files, not symbolic links",
                krate.path
            ));
        }
    }
    let wrapper = format!("{}/{}", krate.path, lints::WRAPPER.1);
    let wrapper = (name == lints::WRAPPER.0).then_some(wrapper.as_str());
    let tests = tests_of(krate);
    let others = shared_tests(index, place);
    for (path, text) in tree
        .texts()
        .filter(|(path, _)| is_rust_under(path, &krate.path))
    {
        let Ok((stream, paths)) = read_rust(path, text) else {
            continue;
        };
        let shared: &[String] = if repo::is_within(path, &tests) {
            &others
        } else {
            &[]
        };
        for found in &paths {
            if brings_in_from_outside(tree, path, found, &krate.path, shared, workspace) {
                problems.insert(format!(
                    "{path}:{}: the deterministic crate {name} brings in Rust code only from .rs files under {}/ and, in its tests, from those under tests/ of deterministic crates of its workspace that it may depend on, not {}",
                    found.line, krate.path, found.path
                ));
            }
        }
        let is_wrapper = Some(path) == wrapper;
        if is_wrapper {
            let mut lines = Vec::new();
            lints::other_files(stream.clone(), &mut lines);
            for line in lines {
                problems.insert(format!(
                    "{path}:{line}: the wrapper module det_math of {} declares no module in another file and includes no file; its exception covers every module inside it",
                    lints::WRAPPER.0
                ));
            }
        }
        let mut found = Vec::new();
        lints::lowerings(stream, &mut found);
        let mut excused = is_wrapper;
        for lowering in found {
            if excused && lowering.is_the_wrappers() {
                excused = false;
                continue;
            }
            for lint in &lowering.lints {
                problems.insert(format!(
                    "{path}:{}: the deterministic crate {name} may not {} {lint}; only one allow or expect of clippy::disallowed_methods in {} of {}, the wrapper module, may",
                    lowering.line,
                    lowering.level,
                    lints::WRAPPER.1,
                    lints::WRAPPER.0,
                ));
            }
        }
    }
}

/// The directory of the integration tests of `krate`.
fn tests_of(krate: &Crate) -> String {
    format!("{}/tests", krate.path)
}

/// The directories from which the tests of the deterministic crate `place`
/// may bring in Rust code of others: `tests/` of each other deterministic
/// crate of its workspace that the rules of the table let it depend on.
///
/// [`check_lowerings`] reads the files in them for that crate and holds what
/// they bring in to the same rule, so it reads each file that is reached
/// this way.
fn shared_tests(index: &Index, place: Place) -> Vec<String> {
    index
        .places()
        .filter(|other| {
            other.name != place.name
                && other.workspace == place.workspace
                && other.krate.deterministic
                && direction(index, place, *other).is_none()
        })
        .map(|other| tests_of(other.krate))
        .collect()
}

/// The problem of a Rust file whose tokens cannot be read.
fn untokenized(path: &str, (line, error): (usize, String)) -> String {
    if line == 0 {
        format!("{path}: cannot be read as Rust tokens: {error}")
    } else {
        format!("{path}:{line}: cannot be read as Rust tokens: {error}")
    }
}

/// The rules of the layout table for the edge `from` -> `to`: the first one
/// it breaks.
pub fn direction(index: &Index, from: Place, to: Place) -> Option<String> {
    if to.name == NESTED_BACKEND {
        return Some(format!(
            "no crate may depend on the nested backend {NESTED_BACKEND}"
        ));
    }
    let (from_workspace, from_entry) = index.workspaces[from.workspace];
    let (to_workspace, _) = index.workspaces[to.workspace];
    let from_layer = index.layer(from);
    let to_layer = index.layer(to);
    if from.workspace != to.workspace {
        if !from_entry.uses.iter().any(|used| used == to_workspace) {
            return Some(format!(
                "crates of {from_workspace} may not depend on crates of {to_workspace}"
            ));
        }
        if !to.krate.export {
            return Some(format!(
                "{} is not an export crate of the workspace {to_workspace}",
                to.name
            ));
        }
        if from_layer.facade_only && !to.krate.facade {
            return Some(format!(
                "a crate of layer {} depends on other workspaces only through facade crates; {} is not one",
                from_layer.id, to.name
            ));
        }
    } else if to.layer > from.layer {
        return Some(format!(
            "a crate of layer {} may not depend on {} of the higher layer {}",
            from_layer.id, to.name, to_layer.id
        ));
    } else if to.layer == from.layer && !from.krate.same_layer.iter().any(|name| name == to.name) {
        return Some(format!(
            "{} is in the same layer {} and is not listed in same-layer of {}",
            to.name, to_layer.id, from.name
        ));
    }
    if from.krate.pure_core && !to.krate.pure_core {
        return Some(format!(
            "the pure-core crate {} may depend only on pure-core crates; {} is not one",
            from.name, to.name
        ));
    }
    if from.krate.pure_core && to.krate.provisional.is_some() {
        return Some(format!(
            "the pure-core crate {} may not depend on the provisional crate {}",
            from.name, to.name
        ));
    }
    None
}

/// The direction of every declared edge, the `same-layer` lists of the
/// crates that were read, and cycles.
fn check_edges(index: &Index, edges: &[Edge], read: &BTreeSet<&str>, problems: &mut Problems) {
    let mut graph: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for edge in edges {
        graph.entry(edge.from).or_default().insert(edge.to);
        let (Some(from), Some(to)) = (index.place(edge.from), index.place(edge.to)) else {
            continue;
        };
        if let Some(rule) = direction(index, from, to) {
            problems.insert(format!(
                "{}: {} {}: {rule}",
                edge.manifest, edge.kind, edge.to
            ));
        }
    }
    for name in read {
        let Some(place) = index.place(name) else {
            continue;
        };
        for listed in &place.krate.same_layer {
            if !graph
                .get(name)
                .is_some_and(|targets| targets.contains(listed.as_str()))
            {
                problems.insert(format!(
                    "{TABLE}: crates.{name}: lists {listed} in same-layer but does not depend on it"
                ));
            }
        }
    }
    for cycle in cycles(&graph) {
        let Some(place) = cycle.first().and_then(|name| index.place(name)) else {
            continue;
        };
        problems.insert(format!(
            "{}/Cargo.toml: the internal dependency graph has a cycle: {}",
            place.krate.path,
            cycle.join(" -> ")
        ));
    }
}

/// Each crate of [`APART`] reaches none of [`UNREACHED`]: not through a
/// dependency of its own of any kind, nor through the normal and build
/// dependencies, optional ones included, of the crates that those reach in
/// turn. Cargo does not build the dev-dependencies of a dependency, so they
/// are not followed. Each dependency of the crate through which one is
/// reached is reported with the shortest path to it.
fn check_apart(dependencies: &Dependencies, problems: &mut Problems) {
    let all = || dependencies.edges.iter().chain(&dependencies.kalyx);
    let mut graph: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for edge in all().filter(|edge| !edge.dev) {
        graph.entry(edge.from).or_default().insert(edge.to);
    }
    for (apart, called) in APART {
        for edge in all().filter(|edge| edge.from == apart) {
            if let Some(path) = path_to_unreached(edge.to, &graph) {
                problems.insert(format!(
                    "{}: {} {}: {called} {apart} {NOT_REACHED}: {apart} -> {}",
                    edge.manifest,
                    edge.kind,
                    edge.to,
                    path.join(" -> ")
                ));
            }
        }
    }
}

/// The shortest path along `graph` from `start` to a crate or package of
/// [`UNREACHED`], both included, the first in the order of names among
/// paths of one length; `None` when `graph` reaches none from `start`.
fn path_to_unreached<'a>(
    start: &'a str,
    graph: &BTreeMap<&'a str, BTreeSet<&'a str>>,
) -> Option<Vec<&'a str>> {
    let mut before: BTreeMap<&str, Option<&str>> = BTreeMap::from([(start, None)]);
    let mut queue = VecDeque::from([start]);
    while let Some(node) = queue.pop_front() {
        if UNREACHED.contains(&node) {
            let mut path = vec![node];
            let mut at = node;
            while let Some(&Some(previous)) = before.get(at) {
                path.push(previous);
                at = previous;
            }
            path.reverse();
            return Some(path);
        }
        for &next in graph.get(node).into_iter().flatten() {
            if let btree_map::Entry::Vacant(unseen) = before.entry(next) {
                unseen.insert(Some(node));
                queue.push_back(next);
            }
        }
    }
    None
}

/// The cycles that a depth-first search of `graph` meets, each starting and
/// ending at its smallest crate.
pub fn cycles<'a>(graph: &BTreeMap<&'a str, BTreeSet<&'a str>>) -> BTreeSet<Vec<&'a str>> {
    fn visit<'a>(
        node: &'a str,
        graph: &BTreeMap<&'a str, BTreeSet<&'a str>>,
        path: &mut Vec<&'a str>,
        done: &mut BTreeSet<&'a str>,
        found: &mut BTreeSet<Vec<&'a str>>,
    ) {
        if let Some(start) = path.iter().position(|seen| *seen == node) {
            let mut cycle = path[start..].to_vec();
            let smallest = (0..cycle.len())
                .min_by_key(|&at| cycle[at])
                .unwrap_or_default();
            cycle.rotate_left(smallest);
            if let Some(&first) = cycle.first() {
                cycle.push(first);
            }
            found.insert(cycle);
            return;
        }
        if done.contains(node) {
            return;
        }
        path.push(node);
        for next in graph.get(node).into_iter().flatten() {
            visit(next, graph, path, done, found);
        }
        path.pop();
        done.insert(node);
    }
    let mut found = BTreeSet::new();
    let mut done = BTreeSet::new();
    for node in graph.keys() {
        visit(node, graph, &mut Vec::new(), &mut done, &mut found);
    }
    found
}

/// A tool workspace: no build script, no procedural-macro library, and
/// external dependencies with exact versions, without a path dependency, a
/// crate of the table or kalyx, in its dependency tables and its
/// `[workspace.dependencies]`. An inherited dependency is checked where
/// `[workspace.dependencies]` declares it, except that it may not name
/// kalyx either.
fn check_tool(
    tree: &Tree,
    index: &Index,
    name: &str,
    tool: &Tool,
    manifests: &Manifests,
    problems: &mut Problems,
) {
    let manifest = format!("{}/Cargo.toml", tool.path);
    let table = match manifests.get(manifest.as_str()) {
        None => {
            problems.insert(format!(
                "{manifest}: missing; the layout table lists the tool workspace {name}"
            ));
            return;
        }
        Some(None) => return,
        Some(Some(table)) => table,
    };
    if has_build_script(tree, &tool.path, table) {
        problems.insert(format!(
            "{manifest}: the tool workspace {name} may not have a build script"
        ));
    }
    if is_proc_macro(table) {
        problems.insert(format!(
            "{manifest}: the tool workspace {name} may not be a procedural-macro library"
        ));
    }
    let declared = table
        .get("workspace")
        .and_then(|workspace| workspace.get("dependencies"))
        .and_then(Value::as_table);
    let declared_table = declared.map(|entries| ("[workspace.dependencies]".to_string(), entries));
    for (kind, entries) in dependency_tables(table).into_iter().chain(declared_table) {
        for (dependency, entry) in entries {
            check_entry(&manifest, &kind, dependency, entry, problems);
            if names_kalyx(dependency, entry, declared) {
                problems.insert(format!(
                    "{manifest}: {kind} {dependency}: {ONLY_THE_ADAPTER}"
                ));
            }
            if let Some(window_lib) = named_window_library(dependency, entry, declared) {
                problems.insert(format!(
                    "{manifest}: {kind} {dependency}: declares the window library {window_lib}, which only the nested backend {NESTED_BACKEND} may declare"
                ));
            }
            if entry.get("workspace").and_then(Value::as_bool) == Some(true) {
                continue;
            }
            if is_krepi(dependency) {
                problems.insert(format!("{manifest}: {kind} {dependency}: {KREPI}"));
            }
            match entry_path(entry) {
                Some(path) => {
                    let rule = match resolve(tree, &tool.path, path) {
                        Err(problem) => format!("the path {path} {problem}"),
                        Ok(_) => format!("{name} may not have path dependencies"),
                    };
                    problems.insert(format!("{manifest}: {kind} {dependency}: {rule}"));
                }
                None if index.names_a_crate(dependency, entry) => {
                    problems.insert(format!(
                        "{manifest}: {kind} {dependency}: {name} may not depend on crates of the layout table"
                    ));
                }
                None => check_exact(&manifest, &kind, dependency, entry, problems),
            }
        }
    }
}

/// The checks of every manifest: no `[patch]` or `[replace]`, no
/// underscore spellings of Cargo keys, no krepi package, and target paths
/// that stay inside the workspace.
fn check_form(tree: &Tree, index: &Index, path: &str, table: &Table, problems: &mut Problems) {
    for key in ["patch", "replace"] {
        if table.contains_key(key) {
            problems.insert(format!("{path}: [{key}] is not allowed"));
        }
    }
    let targets = table.get("target").and_then(Value::as_table);
    let sections = std::iter::once(("".to_string(), table)).chain(
        targets.into_iter().flatten().filter_map(|(target, entry)| {
            entry
                .as_table()
                .map(|entry| (format!("target.'{target}'."), entry))
        }),
    );
    for (prefix, section) in sections {
        for key in ["dev_dependencies", "build_dependencies"] {
            if section.contains_key(key) {
                problems.insert(format!(
                    "{path}: [{prefix}{key}] is not allowed; write {}",
                    key.replace('_', "-")
                ));
            }
        }
    }
    for key in ["proc_macro", "crate_type"] {
        if table.get("lib").is_some_and(|lib| lib.get(key).is_some()) {
            problems.insert(format!(
                "{path}: [lib] {key} is not allowed; write {}",
                key.replace('_', "-")
            ));
        }
    }
    if let Some(name) = package_name(table)
        && is_krepi(name)
    {
        problems.insert(format!("{path}: the package {name}: {KREPI}"));
    }
    let dir = repo::parent(path);
    let package = table.get("package");
    let workspace_package = table
        .get("workspace")
        .and_then(|workspace| workspace.get("package"));
    let named = PACKAGE_PATHS
        .iter()
        .map(|key| {
            (
                format!("package.{key}"),
                package.and_then(|table| table.get(key)),
            )
        })
        .chain(WORKSPACE_PACKAGE_PATHS.iter().map(|key| {
            (
                format!("workspace.package.{key}"),
                workspace_package.and_then(|table| table.get(key)),
            )
        }));
    for (key, value) in named {
        if let Some(Value::String(value)) = value
            && let Err(problem) = resolve(tree, dir, value)
        {
            problems.insert(format!("{path}: the path {value} of {key} {problem}"));
        }
    }
    let boundary = index.boundary(path);
    for target in target_paths(table) {
        if let Some(problem) = escape(tree, dir, target, boundary) {
            problems.insert(format!("{path}: the target path {target} {problem}"));
        }
    }
}

/// The paths of the build script and of the roots of the targets that the
/// manifest `table` names: `package.build`, `[lib] path` and the `path` of
/// each `[[bin]]`, `[[test]]`, `[[bench]]` and `[[example]]`.
fn target_paths(table: &Table) -> Vec<&str> {
    let mut paths: Vec<&str> = Vec::new();
    if let Some(Value::String(build)) = table
        .get("package")
        .and_then(|package| package.get("build"))
    {
        paths.push(build);
    }
    if let Some(lib) = table
        .get("lib")
        .and_then(|lib| lib.get("path"))
        .and_then(Value::as_str)
    {
        paths.push(lib);
    }
    for kind in TARGET_KINDS {
        let entries = table.get(kind).and_then(Value::as_array);
        paths.extend(
            entries
                .into_iter()
                .flatten()
                .filter_map(|entry| entry.get("path").and_then(Value::as_str)),
        );
    }
    paths
}

/// The literal paths of every tracked Rust file stay inside its workspace,
/// or inside the repository for a file outside the workspaces, for every
/// candidate path that each may name. The code that one brings in is in a
/// `.rs` file, since the steps read no other as Rust.
fn check_source_paths(tree: &Tree, index: &Index, problems: &mut Problems) {
    for (path, text) in tree.texts().filter(|(path, _)| path.ends_with(".rs")) {
        let (_, found) = match read_rust(path, text) {
            Ok(read) => read,
            Err(problem) => {
                problems.insert(problem);
                continue;
            }
        };
        let dir = repo::parent(path);
        let boundary = index.boundary(path);
        for found in found {
            if found.kind == source::Kind::Code && !found.path.ends_with(".rs") {
                problems.insert(format!(
                    "{path}:{}: the source path {} brings in code from a file without the ending .rs, which the check does not read",
                    found.line, found.path
                ));
            }
            let problem = found
                .candidates
                .iter()
                .find_map(|candidate| escape(tree, dir, candidate, boundary));
            if let Some(problem) = problem {
                problems.insert(format!(
                    "{path}:{}: the source path {} {problem}",
                    found.line, found.path
                ));
            }
        }
    }
}

/// The tokens of the Rust file `path` and its literal paths, or the problem
/// of a file whose tokens cannot be read.
fn read_rust(path: &str, text: &str) -> Result<(TokenStream, Vec<source::SourcePath>), String> {
    let stream = source::tokens(text).map_err(|error| untokenized(path, error))?;
    let mut found = Vec::new();
    source::source_paths(stream.clone(), stem(path), &mut found);
    Ok((stream, found))
}

/// The name of the Rust file `path` without `.rs`, which a module file
/// gives the directory of its modules, unless it is a `mod.rs` file: only
/// a `mod.rs` file is never a module file named after its module.
fn stem(path: &str) -> Option<&str> {
    let name = file_name(path);
    (name != "mod.rs").then(|| name.strip_suffix(".rs").unwrap_or(name))
}

/// The format, Clippy and test steps run in exactly the tools and the
/// product workspaces that exist.
fn check_coverage(index: &Index, covered: &[&str], problems: &mut Problems) {
    let expected: BTreeSet<&str> = index.roots().into_iter().collect();
    let covered: BTreeSet<&str> = covered.iter().copied().collect();
    for missing in expected.difference(&covered) {
        problems.insert(format!(
            "{COVERAGE_SOURCE}: the fmt, clippy and test steps do not run in the workspace {missing}"
        ));
    }
    for extra in covered.difference(&expected) {
        problems.insert(format!(
            "{COVERAGE_SOURCE}: the fmt, clippy and test steps run in {extra}, which is not a workspace of the layout table with crates"
        ));
    }
}

/// Extracts the Cargo integration-test target name for a file below
/// `<crate_path>/tests/` (`tests/<name>.rs` or `tests/<name>/main.rs`).
fn integration_test_target<'a>(path: &'a str, tests_prefix: &str) -> Option<&'a str> {
    let rel = path.strip_prefix(tests_prefix)?;
    if let Some(stem) = rel.strip_suffix(".rs")
        && !stem.contains('/')
    {
        return Some(stem);
    }
    let dir = rel.strip_suffix("/main.rs")?;
    (!dir.contains('/')).then_some(dir)
}

/// The integration tests of the crates of `workspace`, each as the name of its
/// crate and its own.
pub fn integration_tests_of(tree: &Tree, workspace: &str) -> Result<Vec<(String, String)>, String> {
    let table = table(tree)?;
    let index = Index::new(&table);
    let mut tests = Vec::new();
    for place in index.places() {
        if index.workspaces[place.workspace].0 != workspace {
            continue;
        }
        let prefix = format!("{}/tests/", place.krate.path);
        tests.extend(
            tree.entries()
                .filter_map(|(path, _)| integration_test_target(path, &prefix))
                .map(|test| (place.name.to_string(), test.to_string())),
        );
    }
    Ok(tests)
}

/// The number of integration tests of each product workspace with crates:
/// the files of its crates that are integration-test targets, each of which
/// Cargo builds into a test binary of its own. [`check_test_targets`] keeps
/// the targets that manifests name to the same files.
fn integration_tests<'a>(tree: &Tree, index: &Index<'a>) -> Vec<(&'a str, usize)> {
    let mut tests = [0; 3];
    for place in index.places() {
        let prefix = format!("{}/tests/", place.krate.path);
        tests[place.workspace] += tree
            .entries()
            .filter(|(path, _)| integration_test_target(path, &prefix).is_some())
            .count();
    }
    (0..index.workspaces.len())
        .filter(|&workspace| index.exists(workspace))
        .map(|workspace| (index.workspaces[workspace].0, tests[workspace]))
        .collect()
}

/// No workspace has more integration tests than [`MOST_INTEGRATION_TESTS`]
/// allows.
fn check_integration_tests(tests: &[(&str, usize)], problems: &mut Problems) {
    for (workspace, tests) in tests {
        let most = MOST_INTEGRATION_TESTS
            .iter()
            .find(|(limited, _)| limited == workspace);
        if let Some((_, most)) = most
            && tests > most
        {
            problems.insert(format!(
                "{workspace}: has {tests} integration tests, each a test binary of its own; the time budget of the check allows {most}"
            ));
        }
    }
}

/// Every tracked integration test file (`tests/**/*.rs`) gated by an inner
/// `#![cfg(...)]` feature attribute that compiles empty under default features
/// must be covered by a pass in `check::FEATURE_PASSES` (and listed in
/// `check::FEATURE_TEST_TARGETS` when that pass narrows its test targets) or
/// by `check::PROBE_PASSES`. The probe pass of a workspace that `probe_targets`
/// lists runs only the tests listed there, so it covers no other test;
/// [`probe_tests::check`] reports one that depends on `call-probes` and is not
/// listed.
fn check_feature_gated_tests(
    tree: &Tree,
    index: &Index,
    feature_passes: &[(&str, &str, &str)],
    feature_test_targets: &[(&str, &str, &[&str])],
    probe_passes: &[(&str, &str)],
    probe_targets: &[(&str, &[&str])],
    problems: &mut Problems,
) {
    let mut crates: Vec<(&str, &str, &str)> = Vec::new();
    for place in index.places() {
        let workspace_dir = index.workspaces[place.workspace].1.path.as_str();
        crates.push((workspace_dir, place.name, place.krate.path.as_str()));
    }
    for (name, tool) in &index.layout.tools {
        crates.push((tool.path.as_str(), name.as_str(), tool.path.as_str()));
    }

    for (workspace_dir, crate_name, crate_path) in crates {
        let prefix = format!("{crate_path}/tests/");
        for (path, text) in tree.texts() {
            if !path.starts_with(&prefix) || !path.ends_with(".rs") {
                continue;
            }
            let gates = match source::inner_cfg_feature_gates(text) {
                Ok(gates) => gates,
                Err(error) => {
                    problems.insert(format!("{path}: cannot parse Rust file: {error}"));
                    continue;
                }
            };
            if gates.is_empty() || gates.iter().all(|(_, expr)| expr.compiled_under_default()) {
                continue;
            }

            let target_name = integration_test_target(path, &prefix);
            let mut matched_feature_pass_missing_target = false;
            let covered_by_feature_pass =
                feature_passes.iter().any(|(pass_ws, pass_pkg, features)| {
                    if *pass_ws != workspace_dir || *pass_pkg != crate_name {
                        return false;
                    }
                    let pkg_prefix = format!("{crate_name}/");
                    let enabled: BTreeSet<&str> = features
                        .split(',')
                        .map(str::trim)
                        .filter(|feat| !feat.is_empty())
                        .map(|feat| feat.strip_prefix(&pkg_prefix).unwrap_or(feat))
                        .collect();
                    if !gates.iter().all(|(_, expr)| expr.covered_by_pass(&enabled)) {
                        return false;
                    }
                    if let Some((_, _, narrowed)) = feature_test_targets
                        .iter()
                        .find(|(pkg, feat, _)| pkg == pass_pkg && feat == features)
                    {
                        let listed = target_name
                            .is_some_and(|name| narrowed.windows(2).any(|w| w == ["--test", name]));
                        if !listed {
                            matched_feature_pass_missing_target = true;
                            return false;
                        }
                    }
                    true
                });

            let covered_by_probe_pass = probe_passes.iter().any(|(pass_ws, features)| {
                if *pass_ws != workspace_dir {
                    return false;
                }
                let pkg_prefix = format!("{crate_name}/");
                let enabled: BTreeSet<&str> = features
                    .split(',')
                    .map(str::trim)
                    .filter_map(|feat| feat.strip_prefix(&pkg_prefix))
                    .collect();
                gates.iter().all(|(_, expr)| expr.covered_by_pass(&enabled))
            });

            let mut names = BTreeSet::new();
            for (_, expr) in &gates {
                expr.collect_features(&mut names);
            }
            let listed: Vec<&str> = names.iter().map(String::as_str).collect();
            let left_out = probe_targets.iter().any(|(workspace, tests)| {
                *workspace == workspace_dir
                    && !target_name.is_some_and(|name| tests.contains(&name))
            });
            if !covered_by_feature_pass
                && covered_by_probe_pass
                && left_out
                && !names.contains(probe_tests::FEATURE)
            {
                let first_line = gates.first().map_or(1, |(line, _)| *line);
                problems.insert(format!(
                    "{path}:{first_line}: #![cfg(...)] gates this integration test on features ({}) that only the probe pass of {workspace_dir} turns on, which runs only tests that depend on {}; check::FEATURE_PASSES must turn them on for {crate_name}",
                    listed.join(", "),
                    probe_tests::FEATURE
                ));
                continue;
            }

            if !covered_by_feature_pass && !covered_by_probe_pass {
                let first_line = gates.first().map_or(1, |(line, _)| *line);
                if matched_feature_pass_missing_target {
                    let target = target_name.unwrap_or(path);
                    problems.insert(format!(
                        "{path}:{first_line}: #![cfg(...)] feature-gated integration test {target} is not listed in check::FEATURE_TEST_TARGETS for {crate_name}"
                    ));
                    continue;
                }
                problems.insert(format!(
                    "{path}:{first_line}: #![cfg(...)] gates this integration test on features ({}) that neither check::FEATURE_PASSES nor check::PROBE_PASSES turns on for {crate_name} in {workspace_dir}",
                    listed.join(", ")
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests;
