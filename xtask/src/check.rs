//! `cargo xtask check`: the required checks, in order, stopping at the first
//! failure. With `--job <name>`, only those that [`crate::jobs`] gives to the
//! job of that name.

use std::cell::Cell;
use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, ExitStatus, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use crate::repo::Tree;
use crate::{commits, deps, docs, fetch, golden, jobs, layout, receipt, workflows};

/// The Cargo workspaces that the format, Clippy and test steps cover, as
/// repository-relative directories. The layout step checks that they are
/// exactly the tool workspaces and the product workspaces with crates in the
/// layout table, which the fetch and deps steps read from the table.
pub const WORKSPACES: [&str; 4] = ["xtask", "display", "framework", "desktop"];

/// The commands of the `test` step that are split into parts, so that each
/// part has a duration of its own in the receipt and all of
/// [`COMMAND_TIMEOUT`], as `(fact, first, second)`: the fact under which the
/// receipt would record the whole command, without `_ms`, and two lists of
/// patterns that divide its integration tests by their names. The parts are
/// the command with arguments that choose what it runs, one after the other:
///
/// - `<fact>_build`, `--no-run`: builds every test and runs none;
/// - `<fact>_first`: the unit tests, and the integration tests of `first`;
/// - `<fact>_second`: the integration tests of `second`;
/// - `<fact>_doc`: builds and runs the documentation tests.
///
/// When one part grows too long, change the patterns, and with them the tests
/// that say what each part runs. [`crate::jobs`] checks that exactly one part
/// runs each integration test that is tracked. No pattern may take in
/// `trusted_assets`, which `cargo xtask trusted-assets` runs: Cargo refuses a
/// command that chooses a target without the features that it requires.
pub const SPLIT_TESTS: [(&str, &[&str], &[&str]); 2] = [
    ("framework", &["[!p-z]*"], &["[p-su-z]*", "t[!r]*"]),
    ("desktop_call-probes", &["[!l-z]*"], &["[l-z]*"]),
];

/// The packages that the clippy and test steps build once more with
/// features of their own turned on, as `(workspace, package, features)`,
/// the features separated by commas: `kosmo-server` with its test-only
/// `test-capture` harness and the headless and display server backends with
/// their `test-hooks`, which only tests turn on. The workspace's command
/// builds `kosmo-server` without its feature, which compiles its ordinary
/// paths without capture entrypoints and its
/// `#![cfg(feature = "test-capture")]` tests empty, but both backends with
/// theirs, which the dev-dependencies of `kosmo-sdk` turn on; each pass, run
/// after the workspace commands, builds the package by itself with its
/// features (`clippy --all-targets`) and runs the feature-targeted test
/// suite (narrowed via [`FEATURE_TEST_TARGETS`] where configured), without
/// call probes.
pub const FEATURE_PASSES: [(&str, &str, &str); 3] = [
    ("display", "kosmo-server", "test-capture"),
    ("framework", "kosmo-backend-headless", "test-hooks"),
    ("framework", "kosmo-backend-display", "test-hooks"),
];

/// Optional explicit Cargo test target arguments for entries of
/// [`FEATURE_PASSES`] during the `test` step (`clippy` always checks
/// `--all-targets`). Narrowing `kosmo-server` `test-capture` to the two
/// feature-specific integration binaries avoids re-linking unit tests (none of
/// which are `test-capture`-gated) and heavy property/fuzz binaries already
/// exercised in the default `display` workspace test pass while still running
/// the full `test-capture` harness (including `Bind(17)` rejection) and pixel
/// goldens under `test-capture`.
pub const FEATURE_TEST_TARGETS: [(&str, &str, &[&str]); 1] = [(
    "kosmo-server",
    "test-capture",
    &["--test", "capture_harness", "--test", "golden"],
)];

/// The workspaces that the clippy and test steps cover once more with call
/// probes on, as `(workspace, features)`, the features separated by
/// commas: the `call-probes` of every member that has the feature, and the
/// test hooks that its tests of call relations need: in `display` the
/// compositor, server, and headless server probes, in `framework` those of
/// the headless backend for its `tests/call_relations.rs` together with
/// every probed crate including `kosmo-client` and `kosmo-backend-display`,
/// and in `desktop` those of `kosmo-calc`, `kosmo-shell`, and `kosmo`
/// (`kosmo-calc/call-probes`, `kosmo-calc/test-hooks`, `kosmo-shell/call-probes`,
/// `kosmo/call-probes`, `kosmo/test-hooks`), which turn on both backends' hooks
/// through the facade and the shell call probes for `kosmo-calc`'s
/// `tests/call_relations.rs` and `tests/display_call_relations.rs` as well as
/// `kosmo`'s `tests/desktop_call_relations.rs` and cross-process shell
/// integration tests. Only the command line turns these
/// features on, so the workspace's command and the other passes compile no
/// probe into an entry; this pass, run last, lints the probe code of every
/// target and runs, with the probes compiled in, the tests that
/// [`PROBE_TEST_TARGETS`] lists for the workspace, or every test of a
/// workspace that it does not list.
pub const PROBE_PASSES: [(&str, &str); 3] = [
    (
        "display",
        "kosmo-compositor/call-probes,kosmo-server/call-probes,kosmo-server-headless/call-probes",
    ),
    (
        "framework",
        "kosmo-testkit/call-probes,kosmo-render/call-probes,kosmo-text/call-probes,kosmo-client/call-probes,kosmo-ui/call-probes,kosmo-controls/call-probes,kosmo-math-model/call-probes,kosmo-math-kalyx/call-probes,kosmo-math-layout/call-probes,kosmo-math-controls/call-probes,kosmo-scratchpad/call-probes,kosmo-jobs/call-probes,kosmo-backend-headless/test-hooks,kosmo-backend-headless/call-probes,kosmo-backend-display/call-probes,kosmo-sdk/call-probes",
    ),
    (
        "desktop",
        "kosmo-calc/call-probes,kosmo-calc/test-hooks,kosmo-shell/call-probes,kosmo/call-probes,kosmo/test-hooks",
    ),
];

/// The integration tests that the `test` step runs with call probes on, as
/// `(workspace, tests)`: the files under `tests/` whose content depends on
/// the feature `call-probes`. The workspace's own command has already run
/// every other test without probes, and `clippy` still compiles them all
/// with probes. A workspace that is not listed runs all its tests again.
/// The layout step checks that no test that depends on the feature is
/// missing here and that every test listed here depends on it.
pub const PROBE_TEST_TARGETS: [(&str, &[&str]); 2] = [
    (
        "display",
        &["d4_clipboard_mediation", "quota_and_flood", "socket_guard"],
    ),
    (
        "framework",
        &[
            "call_relations",
            "command_palette",
            "d3_headless_server",
            "frame_clock",
            "layout_counts",
            "layout_visits",
            "math_relayout",
            "palette_model",
            "runner",
            "text_input",
        ],
    ),
];

/// The workspaces that the clippy step lints once more without one of
/// their members, as `(workspace, member)`: `kosmo-testkit` turns on the
/// test hooks of `kosmo-platform` through an ordinary dependency, so
/// every command over the whole workspace builds the hooks. This pass,
/// of library and program targets only, builds the other crates as
/// ordinary builds do, without the hooks, so no code outside tests can
/// name them.
pub const ORDINARY_PASSES: [(&str, &str); 1] = [("framework", "kosmo-testkit")];

/// The environment variable, and its value, that keeps Cargo off the
/// network. Every Cargo command after the fetch step sets it; `cargo fmt`
/// does not accept `--offline`.
pub const OFFLINE: (&str, &str) = ("CARGO_NET_OFFLINE", "true");

/// Per-command wall-clock timeout enforced by [`run_command`] and [`capture`].
/// A command that exceeds this duration is killed, with every process below
/// it, and reaped, so a blocking wait fails within minutes instead of stalling
/// CI until the runner limit, and no compiler or test keeps running.
pub const COMMAND_TIMEOUT: Duration = Duration::from_secs(300);

/// A command run in the repository root.
#[derive(Debug, Clone)]
pub struct Cmd {
    pub program: OsString,
    pub args: Vec<String>,
    /// Environment variables set for the command, in addition to those it
    /// inherits.
    pub env: Vec<(String, String)>,
    /// The fact under which the receipt records how long the command ran,
    /// in milliseconds.
    pub timing: String,
}

impl Cmd {
    /// The command as it is shown: the variables it sets, the program and
    /// the arguments, a pattern in quotes, as a shell needs it.
    pub fn shown(&self) -> String {
        let mut parts: Vec<String> = self
            .env
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect();
        parts.push(self.program.to_string_lossy().into_owned());
        parts.extend(self.args.iter().map(|arg| {
            if arg.contains('[') {
                format!("'{arg}'")
            } else {
                arg.clone()
            }
        }));
        parts.join(" ")
    }
}

/// The offline setting as a variable of a command.
pub fn offline() -> Vec<(String, String)> {
    vec![(OFFLINE.0.to_string(), OFFLINE.1.to_string())]
}

/// Named values that a step observed, in the order it observed them, for the
/// receipt. A step adds them as it goes, so they are kept when it fails.
pub type Facts = Vec<(String, String)>;

/// A check written in this crate, run with the repository root.
pub type Check = Box<dyn Fn(&Path, &mut Facts) -> Result<(), String>>;

/// What a step does.
pub enum Action {
    /// Run commands in order; each must exit with status 0.
    Commands(Vec<Cmd>),
    /// Run a check written in this crate.
    Internal(Check),
}

/// A named step of the check.
pub struct Step {
    pub name: &'static str,
    pub action: Action,
}

/// How a step ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// The step passed.
    Passed,
    /// The step failed, and why.
    Failed(String),
    /// An earlier step failed, so this one did not run.
    NotRun,
}

/// The result of one step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub step: &'static str,
    pub status: Status,
    pub duration: Duration,
    pub facts: Facts,
}

/// The Cargo that runs `cargo xtask`, or `cargo` when it is not known.
pub fn cargo() -> OsString {
    std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into())
}

/// The same Cargo command for each workspace, offline.
fn per_workspace(args: &[&str], trailing: &[&str]) -> Vec<Cmd> {
    WORKSPACES
        .iter()
        .map(|workspace| {
            let mut all: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
            all.push("--manifest-path".into());
            all.push(format!("{workspace}/Cargo.toml"));
            all.extend(trailing.iter().map(|arg| arg.to_string()));
            Cmd {
                program: cargo(),
                args: all,
                env: offline(),
                timing: format!("{workspace}_ms"),
            }
        })
        .collect()
}

/// Each command of `commands`, or its parts if [`SPLIT_TESTS`] lists it.
fn split_tests(commands: Vec<Cmd>) -> Vec<Cmd> {
    commands
        .into_iter()
        .flat_map(|whole| {
            let split = SPLIT_TESTS
                .iter()
                .find(|(fact, ..)| whole.timing == format!("{fact}_ms"));
            let Some((fact, first, second)) = split else {
                return vec![whole];
            };
            let tests = |patterns: &[&'static str]| -> Vec<&'static str> {
                patterns
                    .iter()
                    .flat_map(|pattern| ["--test", pattern])
                    .collect()
            };
            [
                ("build", vec!["--no-run"]),
                ("first", [vec!["--lib", "--bins"], tests(first)].concat()),
                ("second", tests(second)),
                ("doc", vec!["--doc"]),
            ]
            .into_iter()
            .map(|(part, args)| {
                let mut cmd = whole.clone();
                cmd.args.extend(args.into_iter().map(str::to_string));
                cmd.timing = format!("{fact}_{part}_ms");
                cmd
            })
            .collect()
        })
        .collect()
}

/// The same Cargo command for each workspace of `ORDINARY_PASSES`, over
/// the workspace without the member, offline; its time is recorded as
/// `<workspace>_without_<member>_ms`.
fn ordinary_passes(args: &[&str], trailing: &[&str]) -> Vec<Cmd> {
    ORDINARY_PASSES
        .iter()
        .map(|(workspace, member)| {
            let mut all: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
            all.extend([
                "--workspace".to_string(),
                "--exclude".to_string(),
                member.to_string(),
                "--manifest-path".to_string(),
                format!("{workspace}/Cargo.toml"),
            ]);
            all.extend(trailing.iter().map(|arg| arg.to_string()));
            Cmd {
                program: cargo(),
                args: all,
                env: offline(),
                timing: format!("{workspace}_without_{member}_ms"),
            }
        })
        .collect()
}

/// The same Cargo command for each package of `FEATURE_PASSES`, with its
/// feature on, offline; its time is recorded as `<package>_<feature>_ms`.
fn feature_passes(args: &[&str], trailing: &[&str]) -> Vec<Cmd> {
    FEATURE_PASSES
        .iter()
        .map(|(workspace, package, feature)| {
            let mut all: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
            all.extend([
                "--package".to_string(),
                package.to_string(),
                "--features".to_string(),
                feature.to_string(),
                "--manifest-path".to_string(),
                format!("{workspace}/Cargo.toml"),
            ]);
            if args.first().copied() == Some("test")
                && let Some((_, _, targets)) = FEATURE_TEST_TARGETS
                    .iter()
                    .find(|(pkg, feat, _)| pkg == package && feat == feature)
            {
                all.extend(targets.iter().map(|arg| arg.to_string()));
            }
            all.extend(trailing.iter().map(|arg| arg.to_string()));
            Cmd {
                program: cargo(),
                args: all,
                env: offline(),
                timing: format!("{package}_{feature}_ms"),
            }
        })
        .collect()
}

/// The same Cargo command for each workspace of `PROBE_PASSES`, over the
/// whole workspace with its features on, offline; `cargo test` runs only
/// the tests of [`PROBE_TEST_TARGETS`] where that lists the workspace. Its
/// time is recorded as `<workspace>_call-probes_ms`.
fn probe_passes(args: &[&str], trailing: &[&str]) -> Vec<Cmd> {
    PROBE_PASSES
        .iter()
        .map(|(workspace, features)| {
            let mut all: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
            all.extend([
                "--workspace".to_string(),
                "--features".to_string(),
                features.to_string(),
                "--manifest-path".to_string(),
                format!("{workspace}/Cargo.toml"),
            ]);
            if args.first().copied() == Some("test")
                && let Some((_, tests)) = PROBE_TEST_TARGETS
                    .iter()
                    .find(|(listed, _)| listed == workspace)
            {
                for test in *tests {
                    all.extend(["--test".to_string(), test.to_string()]);
                }
            }
            all.extend(trailing.iter().map(|arg| arg.to_string()));
            Cmd {
                program: cargo(),
                args: all,
                env: offline(),
                timing: format!("{workspace}_call-probes_ms"),
            }
        })
        .collect()
}

/// The steps of `cargo xtask check`, in the order they run.
pub fn steps() -> Vec<Step> {
    vec![
        Step {
            name: "layout",
            action: Action::Internal(Box::new(layout::run)),
        },
        Step {
            name: "goldens",
            action: Action::Internal(Box::new(golden::run)),
        },
        Step {
            name: "fetch",
            action: Action::Internal(Box::new(fetch::run)),
        },
        Step {
            name: "deps",
            action: Action::Internal(Box::new(deps::run)),
        },
        Step {
            name: "fmt",
            action: Action::Commands(per_workspace(&["fmt", "--all", "--check"], &[])),
        },
        Step {
            name: "clippy",
            action: Action::Commands(
                [
                    per_workspace(
                        &["clippy", "--workspace", "--all-targets", "--locked"],
                        &["--", "-D", "warnings"],
                    ),
                    ordinary_passes(&["clippy", "--locked"], &["--", "-D", "warnings"]),
                    feature_passes(
                        &["clippy", "--all-targets", "--locked"],
                        &["--", "-D", "warnings"],
                    ),
                    probe_passes(
                        &["clippy", "--all-targets", "--locked"],
                        &["--", "-D", "warnings"],
                    ),
                ]
                .concat(),
            ),
        },
        Step {
            name: "test",
            action: Action::Commands(split_tests(
                [
                    per_workspace(&["test", "--workspace", "--locked"], &[]),
                    feature_passes(&["test", "--locked"], &[]),
                    probe_passes(&["test", "--locked"], &[]),
                ]
                .concat(),
            )),
        },
        Step {
            name: "docs",
            action: Action::Internal(Box::new(|root, _| docs::run(root))),
        },
        Step {
            name: "commits",
            action: Action::Internal(Box::new(commits::run)),
        },
        Step {
            name: "workflows",
            action: Action::Internal(Box::new(check_workflows)),
        },
    ]
}

/// The workflows step on the tracked files.
fn check_workflows(root: &Path, facts: &mut Facts) -> Result<(), String> {
    check_workflows_in(&Tree::load(root)?, facts)
}

/// The workflows step on `tree`; the files it read become facts.
fn check_workflows_in(tree: &Tree, facts: &mut Facts) -> Result<(), String> {
    let files: Vec<&str> = tree
        .entries()
        .map(|(path, _)| path)
        .filter(|path| workflows::is_workflow(path))
        .collect();
    if files.is_empty() {
        println!("workflows: no workflow files");
    } else {
        println!("workflows: {}", files.join(", "));
    }
    facts.push(("files".to_string(), files.join(", ")));
    let mut problems = workflows::check(tree.contents());
    problems.extend(jobs::workflow_problems(tree));
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems.join("\n"))
    }
}

/// Runs `steps` in order in `root` and stops at the first failure. Every
/// step has an outcome; those after a failure did not run.
pub fn run_steps(root: &Path, steps: &[Step]) -> Vec<Outcome> {
    let mut outcomes = Vec::new();
    let mut failed = false;
    for step in steps {
        let mut facts = Facts::new();
        if failed {
            outcomes.push(Outcome {
                step: step.name,
                status: Status::NotRun,
                duration: Duration::ZERO,
                facts,
            });
            continue;
        }
        println!("==> {}", step.name);
        let started = Instant::now();
        let result = match &step.action {
            Action::Commands(commands) => commands.iter().try_for_each(|cmd| {
                let started = Instant::now();
                let result = run_command(root, cmd);
                facts.push((
                    cmd.timing.clone(),
                    started.elapsed().as_millis().to_string(),
                ));
                result
            }),
            Action::Internal(check) => check(root, &mut facts),
        };
        let status = match result {
            Ok(()) => Status::Passed,
            Err(detail) => {
                failed = true;
                Status::Failed(detail)
            }
        };
        outcomes.push(Outcome {
            step: step.name,
            status,
            duration: started.elapsed(),
            facts,
        });
    }
    outcomes
}

/// The failed step and why it failed, if one did.
pub fn failure(outcomes: &[Outcome]) -> Option<(&'static str, &str)> {
    outcomes.iter().find_map(|outcome| match &outcome.status {
        Status::Failed(detail) => Some((outcome.step, detail.as_str())),
        _ => None,
    })
}

fn format_timeout(timeout: Duration) -> String {
    if timeout.subsec_nanos() == 0 {
        format!("{}s", timeout.as_secs())
    } else {
        format!("{}ms", timeout.as_millis())
    }
}

/// Every process and its parent, one pair per line, as `ps` shows them now, or
/// `None` when it cannot.
fn listed_processes() -> Option<String> {
    let output = Command::new("ps")
        .args(["-A", "-o", "pid=", "-o", "ppid="])
        .output()
        .ok()?;
    let text = String::from_utf8(output.stdout).ok()?;
    (output.status.success() && !text.trim().is_empty()).then_some(text)
}

/// `roots` and every process below them in `listed`.
fn process_tree(listed: &str, roots: &[u32]) -> Vec<u32> {
    let processes: Vec<(u32, u32)> = listed
        .lines()
        .filter_map(|line| {
            let mut ids = line.split_whitespace().map(str::parse);
            Some((ids.next()?.ok()?, ids.next()?.ok()?))
        })
        .collect();
    let mut tree = roots.to_vec();
    let mut at = 0;
    while let Some(&parent) = tree.get(at) {
        for (process, above) in &processes {
            if *above == parent && !tree.contains(process) {
                tree.push(*process);
            }
        }
        at += 1;
    }
    tree
}

/// Sends `signal` to `processes`; one that has ended is no failure.
fn send(signal: &str, processes: &[u32]) {
    let _ = Command::new("kill")
        .arg(signal)
        .args(processes.iter().map(u32::to_string))
        .stderr(Stdio::null())
        .status();
}

/// The most times that [`end`] looks for processes that it has not stopped.
const MOST_LOOKS: usize = 20;

/// Kills `child` and every process below it, such as the compilers and the
/// tests that Cargo started, and waits for `child`. `list` gives the processes
/// as [`listed_processes`] does; without them only `child` ends. The result
/// says when some may still run.
///
/// In a process group of its own, the command would no longer end with the
/// check when Ctrl-C ends that in a terminal. So the processes are looked up,
/// and stopped before they are killed: a stopped process starts no other, so
/// the last look finds nothing new. One that was found ends also if its
/// parent has ended since. One whose parent had ended before the first look
/// is below another process by then, and stays.
fn end(child: &mut Child, list: impl Fn() -> Option<String>) -> &'static str {
    let mut found = vec![child.id()];
    let mut stopped = 0;
    let mut missed = "; it kept starting processes, so some may still run";
    for _ in 0..MOST_LOOKS {
        send("-STOP", &found[stopped..]);
        stopped = found.len();
        let Some(listed) = list() else {
            missed = "; its processes could not be listed, so some may still run";
            break;
        };
        found = process_tree(&listed, &found);
        if found.len() == stopped {
            missed = "";
            break;
        }
    }
    send("-KILL", &found);
    let _ = child.kill();
    let _ = child.wait();
    missed
}

fn wait_with_timeout(
    child: &mut Child,
    timeout: Duration,
    shown: &str,
) -> Result<ExitStatus, String> {
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) => {
                let elapsed = started.elapsed();
                if elapsed >= timeout {
                    let missed = end(child, listed_processes);
                    return Err(format!(
                        "`{shown}` timed out after {}{missed}",
                        format_timeout(timeout)
                    ));
                }
                let remaining = timeout.saturating_sub(elapsed);
                thread::sleep(remaining.min(Duration::from_millis(20)));
            }
            Err(error) => {
                let missed = end(child, listed_processes);
                return Err(format!("cannot wait for `{shown}`: {error}{missed}"));
            }
        }
    }
}

thread_local! {
    /// How long a command may run: [`COMMAND_TIMEOUT`], but in the test that
    /// sees a command run out of time.
    static LIMIT: Cell<Duration> = const { Cell::new(COMMAND_TIMEOUT) };
}

/// Runs `cmd` in `root`, its output going to this process's, failing when it
/// exceeds `timeout` or exits with a non-zero status.
pub fn run_command_with_timeout(root: &Path, cmd: &Cmd, timeout: Duration) -> Result<(), String> {
    let shown = cmd.shown();
    println!("$ {shown}");
    let mut child = Command::new(&cmd.program)
        .args(&cmd.args)
        .envs(cmd.env.iter().map(|(name, value)| (name, value)))
        .current_dir(root)
        .spawn()
        .map_err(|error| format!("cannot run `{shown}`: {error}"))?;
    let status = wait_with_timeout(&mut child, timeout, &shown)?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("`{shown}` exited with {status}"))
    }
}

/// Runs `cmd` in `root`, its output going to this process's, and fails
/// when it exceeds [`COMMAND_TIMEOUT`] or does not exit with status 0.
pub fn run_command(root: &Path, cmd: &Cmd) -> Result<(), String> {
    run_command_with_timeout(root, cmd, LIMIT.get())
}

/// Runs `cmd` in `root` with its output captured, draining stdout and stderr
/// concurrently on helper threads and enforcing `timeout`. The standard error
/// follows on this process's standard error when the command succeeds, and in
/// the error, each line indented, when it fails.
pub fn capture_with_timeout(root: &Path, cmd: &Cmd, timeout: Duration) -> Result<Vec<u8>, String> {
    let shown = cmd.shown();
    println!("$ {shown}");
    let mut child = Command::new(&cmd.program)
        .args(&cmd.args)
        .envs(cmd.env.iter().map(|(name, value)| (name, value)))
        .current_dir(root)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("cannot run `{shown}`: {error}"))?;

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let stdout_reader = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut pipe) = stdout_pipe {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });
    let stderr_reader = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut pipe) = stderr_pipe {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });

    let status = wait_with_timeout(&mut child, timeout, &shown)?;
    let stdout_bytes = stdout_reader.join().unwrap_or_default();
    let stderr_bytes = stderr_reader.join().unwrap_or_default();
    let stderr = String::from_utf8_lossy(&stderr_bytes);
    if status.success() {
        eprint!("{stderr}");
        Ok(stdout_bytes)
    } else {
        let mut problem = format!("`{shown}` exited with {status}");
        for line in stderr.lines().filter(|line| !line.trim().is_empty()) {
            problem.push_str("\n  ");
            problem.push_str(line.trim_end());
        }
        Err(problem)
    }
}

/// Runs `cmd` in `root` with its output captured and returns its standard
/// output, enforcing [`COMMAND_TIMEOUT`]. The standard error follows on this
/// process's standard error when the command succeeds, and in the error, each
/// line indented, when it fails.
pub fn capture(root: &Path, cmd: &Cmd) -> Result<Vec<u8>, String> {
    capture_with_timeout(root, cmd, LIMIT.get())
}

/// Runs every command of `commands` in `root`, also after one fails, and
/// records how long each ran. Fails with every failure, one per command.
pub fn run_each(root: &Path, commands: &[Cmd], facts: &mut Facts) -> Result<(), String> {
    let mut failures = Vec::new();
    for cmd in commands {
        let started = Instant::now();
        let result = capture(root, cmd);
        facts.push((
            cmd.timing.clone(),
            started.elapsed().as_millis().to_string(),
        ));
        if let Err(failure) = result {
            failures.push(failure);
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("\n"))
    }
}

/// Entry point of `cargo xtask check`. With `job`, only the part of the check
/// that this job has runs. With `receipt`, the run is recorded there whether
/// it passes or fails.
pub fn run(root: PathBuf, job: Option<&str>, receipt: Option<PathBuf>) -> ExitCode {
    if run_with(&root, job, receipt.as_deref(), chosen) {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// The steps of `job`, or of the whole check without one.
fn chosen(root: &Path, job: Option<&str>) -> Result<Vec<Step>, String> {
    job.map_or_else(|| Ok(steps()), |name| jobs::steps_of(root, name))
}

/// Runs the steps that `choose` gives for `job`, writes the receipt, and
/// returns whether both worked.
fn run_with(
    root: &Path,
    job: Option<&str>,
    receipt: Option<&Path>,
    choose: impl Fn(&Path, Option<&str>) -> Result<Vec<Step>, String>,
) -> bool {
    let steps = match choose(root, job) {
        Ok(steps) => steps,
        Err(problem) => {
            eprintln!("{problem}");
            return false;
        }
    };
    let start = receipt
        .as_ref()
        .map(|_| (receipt::GitState::read(root), receipt::Tools::read(root)));
    let outcomes = run_steps(root, &steps);
    let mut passed = match failure(&outcomes) {
        None => {
            println!("check passed");
            true
        }
        Some((step, detail)) => {
            eprintln!("{detail}");
            eprintln!("check failed at step {step}");
            false
        }
    };
    if let (Some(path), Some((before, tools))) = (receipt, start) {
        let after = receipt::GitState::read(root);
        let text = receipt::render(
            job,
            &before,
            &after,
            &outcomes,
            &tools,
            &receipt::Environment::read(),
        );
        match receipt::write(path, &text) {
            Ok(()) => println!("receipt written to {}", path.display()),
            Err(error) => {
                eprintln!("cannot write the receipt {}: {error}", path.display());
                passed = false;
            }
        }
    }
    passed
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::BTreeSet;
    use std::rc::Rc;

    use super::*;
    use crate::repo::Entry;

    const ORDER: [&str; 10] = [
        "layout",
        "goldens",
        "fetch",
        "deps",
        "fmt",
        "clippy",
        "test",
        "docs",
        "commits",
        "workflows",
    ];

    #[test]
    fn the_test_step_runs_no_ignored_test() {
        let step = steps()
            .into_iter()
            .find(|step| step.name == "test")
            .expect("there is a test step");
        let Action::Commands(commands) = step.action else {
            panic!("the test step runs Cargo");
        };
        for cmd in &commands {
            let ignored = |arg: &String| arg == "--ignored" || arg == "--include-ignored";
            assert!(!cmd.args.iter().any(ignored), "{}", cmd.shown());
        }
    }

    #[test]
    fn steps_run_in_the_documented_order() {
        let names: Vec<&str> = steps().iter().map(|step| step.name).collect();
        assert_eq!(names, ORDER);
    }

    #[test]
    fn command_steps_cover_every_workspace() {
        for step in steps() {
            if let Action::Commands(commands) = step.action {
                let targets: Vec<&str> = commands
                    .iter()
                    .map(|cmd| {
                        let at = cmd.args.iter().position(|arg| arg == "--manifest-path");
                        cmd.args[at.expect("each command names a manifest") + 1].as_str()
                    })
                    .collect();
                let mut expected = vec![
                    "xtask/Cargo.toml",
                    "display/Cargo.toml",
                    "framework/Cargo.toml",
                    "desktop/Cargo.toml",
                ];
                // The pass without the testkit.
                if step.name == "clippy" {
                    expected.push("framework/Cargo.toml");
                }
                // The tests of the framework are four commands.
                if step.name == "test" {
                    expected.splice(2..2, ["framework/Cargo.toml"; 3]);
                }
                // The test-hooks/test-capture passes and the probe passes of
                // the display, framework, and desktop workspaces.
                if step.name == "clippy" || step.name == "test" {
                    expected.extend([
                        "display/Cargo.toml",
                        "framework/Cargo.toml",
                        "framework/Cargo.toml",
                        "display/Cargo.toml",
                        "framework/Cargo.toml",
                        "desktop/Cargo.toml",
                    ]);
                }
                // So are those of the desktop with call probes.
                if step.name == "test" {
                    expected.extend(["desktop/Cargo.toml"; 3]);
                }
                assert_eq!(targets, expected, "{}", step.name);
            }
        }
    }

    /// The commands of the test step.
    fn tests() -> Vec<Cmd> {
        let step = steps()
            .into_iter()
            .find(|step| step.name == "test")
            .expect("there is a test step");
        let Action::Commands(commands) = step.action else {
            panic!("the test step runs Cargo");
        };
        commands
    }

    #[test]
    fn the_tests_of_the_framework_and_the_probe_pass_of_the_desktop_run_in_parts() {
        let commands = tests();
        // Written out in full: the parts are the command of every other
        // workspace, each with what it chooses.
        let defaults = [
            (
                "xtask_ms",
                "test --workspace --locked --manifest-path xtask/Cargo.toml",
            ),
            (
                "display_ms",
                "test --workspace --locked --manifest-path display/Cargo.toml",
            ),
            (
                "framework_build_ms",
                "test --workspace --locked --manifest-path framework/Cargo.toml --no-run",
            ),
            (
                "framework_first_ms",
                "test --workspace --locked --manifest-path framework/Cargo.toml --lib --bins --test [!p-z]*",
            ),
            (
                "framework_second_ms",
                "test --workspace --locked --manifest-path framework/Cargo.toml --test [p-su-z]* --test t[!r]*",
            ),
            (
                "framework_doc_ms",
                "test --workspace --locked --manifest-path framework/Cargo.toml --doc",
            ),
            (
                "desktop_ms",
                "test --workspace --locked --manifest-path desktop/Cargo.toml",
            ),
        ];
        let probes = "test --locked --workspace --features kosmo-calc/call-probes,kosmo-calc/test-hooks,kosmo-shell/call-probes,kosmo/call-probes,kosmo/test-hooks --manifest-path desktop/Cargo.toml";
        let desktop = [
            ("desktop_call-probes_build_ms", "--no-run"),
            (
                "desktop_call-probes_first_ms",
                "--lib --bins --test [!l-z]*",
            ),
            ("desktop_call-probes_second_ms", "--test [l-z]*"),
            ("desktop_call-probes_doc_ms", "--doc"),
        ];
        let found: Vec<(&str, String)> = commands
            .iter()
            .map(|cmd| (cmd.timing.as_str(), cmd.args.join(" ")))
            .collect();
        assert_eq!(
            found[..defaults.len()],
            defaults.map(|(timing, args)| (timing, args.to_string()))
        );
        assert_eq!(
            found[found.len() - desktop.len()..],
            desktop.map(|(timing, args)| (timing, format!("{probes} {args}")))
        );
        for cmd in &commands {
            assert_eq!(cmd.program, cargo(), "{}", cmd.shown());
            assert_eq!(cmd.env, offline(), "{}", cmd.shown());
        }
        // As it is shown, a shell takes the pattern as Cargo gets it.
        assert!(
            commands[4]
                .shown()
                .ends_with(" --test '[p-su-z]*' --test 't[!r]*'")
        );
    }

    /// The features that `PROBE_PASSES` turns on for the display workspace.
    const DISPLAY_PROBE_FEATURES: [&str; 3] = [
        "kosmo-compositor/call-probes",
        "kosmo-server/call-probes",
        "kosmo-server-headless/call-probes",
    ];

    /// The features that `PROBE_PASSES` turns on for the framework.
    const FRAMEWORK_PROBE_FEATURES: [&str; 16] = [
        "kosmo-testkit/call-probes",
        "kosmo-render/call-probes",
        "kosmo-text/call-probes",
        "kosmo-client/call-probes",
        "kosmo-ui/call-probes",
        "kosmo-controls/call-probes",
        "kosmo-math-model/call-probes",
        "kosmo-math-kalyx/call-probes",
        "kosmo-math-layout/call-probes",
        "kosmo-math-controls/call-probes",
        "kosmo-scratchpad/call-probes",
        "kosmo-jobs/call-probes",
        "kosmo-backend-headless/test-hooks",
        "kosmo-backend-headless/call-probes",
        "kosmo-backend-display/call-probes",
        "kosmo-sdk/call-probes",
    ];

    /// The features that `PROBE_PASSES` turns on for the desktop.
    const DESKTOP_PROBE_FEATURES: [&str; 5] = [
        "kosmo-calc/call-probes",
        "kosmo-calc/test-hooks",
        "kosmo-shell/call-probes",
        "kosmo/call-probes",
        "kosmo/test-hooks",
    ];

    #[test]
    fn clippy_and_test_build_the_test_hooks_and_the_call_probes_in_passes_of_their_own() {
        for step in steps() {
            if step.name != "clippy" && step.name != "test" {
                continue;
            }
            let Action::Commands(commands) = step.action else {
                panic!("the {} step runs Cargo", step.name);
            };
            // The parts of a split command turn on what it does; the first of
            // them, with the name of the whole, stands for all of them here.
            let commands: Vec<Cmd> = commands
                .into_iter()
                .filter_map(|mut cmd| {
                    for (fact, ..) in SPLIT_TESTS {
                        if let Some(part) = cmd.timing.strip_prefix(&format!("{fact}_")) {
                            match part {
                                "build_ms" => cmd.timing = format!("{fact}_ms"),
                                "first_ms" | "second_ms" | "doc_ms" => return None,
                                _ => {}
                            }
                        }
                    }
                    Some(cmd)
                })
                .collect();
            let (others, passes) = commands.split_at(commands.len() - 6);
            // The workspace commands and the pass without the testkit turn
            // on no feature.
            for cmd in others {
                assert!(
                    !cmd.args.iter().any(|arg| arg.starts_with("--features")),
                    "{}",
                    cmd.shown()
                );
            }
            let [
                server_capture,
                headless_hooks,
                display_hooks,
                display,
                framework,
                desktop,
            ] = passes
            else {
                panic!("the {} step ends with six passes", step.name);
            };
            // The test-only feature passes of kosmo-server (`test-capture`)
            // and the headless/display backends (`test-hooks`), without probes.
            for (pass, pkg, feature) in [
                (server_capture, "kosmo-server", "test-capture"),
                (headless_hooks, "kosmo-backend-headless", "test-hooks"),
                (display_hooks, "kosmo-backend-display", "test-hooks"),
            ] {
                let window = ["--package", pkg, "--features", feature];
                assert!(
                    pass.args.windows(4).any(|args| args == window),
                    "{}",
                    pass.shown()
                );
                assert!(!pass.args.iter().any(|arg| arg == "--workspace"));
                assert!(
                    !pass.args.iter().any(|arg| arg.contains("call-probes")),
                    "{}",
                    pass.shown()
                );
                assert_eq!(pass.timing, format!("{pkg}_{feature}_ms"));
                let narrowed = FEATURE_TEST_TARGETS
                    .iter()
                    .find(|(p, f, _)| *p == pkg && *f == feature)
                    .map(|(_, _, targets)| *targets);
                if step.name == "clippy" {
                    assert!(
                        pass.args.iter().any(|arg| arg == "--all-targets"),
                        "{}",
                        pass.shown()
                    );
                    assert!(
                        !pass.args.iter().any(|arg| arg == "--test"),
                        "clippy feature pass must lint all targets, not narrowed --test args: {}",
                        pass.shown()
                    );
                } else if let Some(targets) = narrowed {
                    let tail: Vec<&str> = pass.args
                        [pass.args.len().saturating_sub(targets.len())..]
                        .iter()
                        .map(String::as_str)
                        .collect();
                    assert_eq!(
                        tail.as_slice(),
                        targets,
                        "test feature pass must carry FEATURE_TEST_TARGETS: {}",
                        pass.shown()
                    );
                }
            }
            // The whole display, framework, and desktop workspaces with every
            // call probe and the test hooks needed by the tests of call
            // relations.
            let display_features = DISPLAY_PROBE_FEATURES.join(",");
            let framework_features = FRAMEWORK_PROBE_FEATURES.join(",");
            let desktop_features = DESKTOP_PROBE_FEATURES.join(",");
            for (probes, workspace, features) in [
                (display, "display", display_features.as_str()),
                (framework, "framework", framework_features.as_str()),
                (desktop, "desktop", desktop_features.as_str()),
            ] {
                let window = ["--workspace", "--features", features];
                assert!(
                    probes.args.windows(3).any(|args| args == window),
                    "{}",
                    probes.shown()
                );
                let manifest = format!("{workspace}/Cargo.toml");
                let window = ["--manifest-path", manifest.as_str()];
                assert!(
                    probes.args.windows(2).any(|args| args == window),
                    "{}",
                    probes.shown()
                );
                assert!(!probes.args.iter().any(|arg| arg == "--package"));
                assert_eq!(probes.env, offline());
                assert_eq!(probes.timing, format!("{workspace}_call-probes_ms"));
                let targets = probes.args.iter().any(|arg| arg == "--all-targets");
                assert_eq!(targets, step.name == "clippy", "{}", probes.shown());
                // Clippy compiles every target; only the tests are narrowed.
                let named: Vec<&str> = probes
                    .args
                    .windows(2)
                    .filter(|args| args[0] == "--test")
                    .map(|args| args[1].as_str())
                    .collect();
                let listed: &[&str] = PROBE_TEST_TARGETS
                    .iter()
                    .find(|(listed, _)| step.name == "test" && *listed == workspace)
                    .map_or(&[], |(_, tests)| *tests);
                assert_eq!(named, listed, "{}", probes.shown());
            }
        }
    }

    /// The features that the tracked manifests of the members of
    /// `workspace` declare, as `<package>/<feature>`, and those of them that
    /// are `call-probes`.
    fn member_features(tree: &Tree, workspace: &str) -> (BTreeSet<String>, BTreeSet<String>) {
        let mut declared: BTreeSet<String> = BTreeSet::new();
        let mut probes: BTreeSet<String> = BTreeSet::new();
        for (path, text) in tree.texts() {
            if !path.starts_with(&format!("{workspace}/")) || !path.ends_with("/Cargo.toml") {
                continue;
            }
            let manifest: toml::Table = text.parse().expect("the manifest parses");
            let Some(name) = manifest
                .get("package")
                .and_then(|package| package.get("name"))
                .and_then(toml::Value::as_str)
            else {
                continue;
            };
            let own = manifest.get("features").and_then(toml::Value::as_table);
            for feature in own.into_iter().flatten().map(|(feature, _)| feature) {
                declared.insert(format!("{name}/{feature}"));
                if feature == "call-probes" {
                    probes.insert(format!("{name}/{feature}"));
                }
            }
        }
        (declared, probes)
    }

    #[test]
    fn the_probe_pass_turns_on_the_call_probes_of_every_member_that_has_them() {
        let tree = Tree::load(&crate::repo::root()).expect("the tracked files load");
        // A pass for exactly the workspaces with members that have the
        // feature, so a workspace whose first probe comes later gets one.
        let with_probes: BTreeSet<&str> = WORKSPACES
            .into_iter()
            .filter(|workspace| !member_features(&tree, workspace).1.is_empty())
            .collect();
        let listed: BTreeSet<&str> = PROBE_PASSES
            .iter()
            .map(|(workspace, _)| *workspace)
            .collect();
        assert_eq!(listed, with_probes, "the workspaces with call probes");
        assert_eq!(listed.len(), PROBE_PASSES.len(), "one pass per workspace");
        for (workspace, features) in PROBE_PASSES {
            let (declared, probes) = member_features(&tree, workspace);
            let on: Vec<&str> = features.split(',').collect();
            for feature in &on {
                assert!(declared.contains(*feature), "{workspace}: {feature}");
                if let Some(package) = feature.strip_suffix("/test-hooks") {
                    // Only for a package whose test of call relations
                    // needs them.
                    assert!(
                        probes.contains(&format!("{package}/call-probes")),
                        "{feature}"
                    );
                }
            }
            let turned_on: BTreeSet<String> = on
                .iter()
                .filter(|feature| feature.ends_with("/call-probes"))
                .map(|feature| feature.to_string())
                .collect();
            assert_eq!(turned_on, probes, "{workspace}");
            assert!(
                on.iter()
                    .all(|feature| feature.ends_with("/call-probes")
                        || feature.ends_with("/test-hooks")),
                "{features}"
            );
        }
    }

    #[test]
    fn clippy_lints_the_framework_once_more_without_the_testkit() {
        for step in steps() {
            let Action::Commands(commands) = step.action else {
                continue;
            };
            let excluding: Vec<&Cmd> = commands
                .iter()
                .filter(|cmd| cmd.args.iter().any(|arg| arg == "--exclude"))
                .collect();
            if step.name != "clippy" {
                assert!(excluding.is_empty(), "{}: {excluding:?}", step.name);
                continue;
            }
            let [pass] = excluding[..] else {
                panic!("the clippy step has one pass without a member: {excluding:?}");
            };
            // After the workspace commands and before the feature passes.
            assert_eq!(
                commands.iter().position(|cmd| cmd.timing == pass.timing),
                Some(WORKSPACES.len()),
                "{}",
                pass.shown()
            );
            assert_eq!(
                pass.args,
                [
                    "clippy",
                    "--locked",
                    "--workspace",
                    "--exclude",
                    "kosmo-testkit",
                    "--manifest-path",
                    "framework/Cargo.toml",
                    "--",
                    "-D",
                    "warnings",
                ]
            );
            // Test targets would bring the testkit back as a dev-dependency,
            // and a feature could turn the hooks on.
            for arg in &pass.args {
                assert!(
                    !arg.starts_with("--all-targets")
                        && !arg.starts_with("--tests")
                        && !arg.starts_with("--features")
                        && !arg.starts_with("--all-features"),
                    "{}",
                    pass.shown()
                );
            }
            assert_eq!(pass.env, offline());
            assert_eq!(pass.timing, "framework_without_kosmo-testkit_ms");
        }
    }

    /// The real step list with `failing` replaced by a failing action and
    /// every other step replaced by one that records that it ran and adds a
    /// fact.
    fn with_failure(failing: &str, ran: &Rc<RefCell<Vec<&'static str>>>) -> Vec<Step> {
        steps()
            .into_iter()
            .map(|step| {
                let name = step.name;
                let action = if name == failing {
                    match step.action {
                        // A real process that exits with a non-zero status.
                        Action::Commands(_) => Action::Commands(vec![Cmd {
                            program: "sh".into(),
                            args: vec!["-c".into(), "exit 3".into()],
                            env: Vec::new(),
                            timing: "sh_ms".to_string(),
                        }]),
                        Action::Internal(_) => Action::Internal(Box::new(|_, facts| {
                            facts.push(("seen".to_string(), "before failing".to_string()));
                            Err("forced failure".to_string())
                        })),
                    }
                } else {
                    let ran = Rc::clone(ran);
                    Action::Internal(Box::new(move |_, facts| {
                        ran.borrow_mut().push(name);
                        facts.push(("ran".to_string(), name.to_string()));
                        Ok(())
                    }))
                };
                Step { name, action }
            })
            .collect()
    }

    fn assert_fails_at(failing: &'static str) {
        let ran = Rc::new(RefCell::new(Vec::new()));
        let steps = with_failure(failing, &ran);
        let outcomes = run_steps(Path::new("."), &steps);
        let (step, _) = failure(&outcomes).expect("the check fails");
        assert_eq!(step, failing);
        let before: Vec<&str> = ORDER
            .iter()
            .copied()
            .take_while(|name| *name != failing)
            .collect();
        assert_eq!(
            *ran.borrow(),
            before,
            "steps after the failure must not run"
        );
        let names: Vec<&str> = outcomes.iter().map(|outcome| outcome.step).collect();
        assert_eq!(names, ORDER, "every step has an outcome");
        let failed_at = ORDER.iter().position(|name| *name == failing).unwrap();
        for (index, outcome) in outcomes.iter().enumerate() {
            match index.cmp(&failed_at) {
                std::cmp::Ordering::Less => {
                    assert_eq!(outcome.status, Status::Passed);
                    assert_eq!(
                        outcome.facts,
                        [("ran".to_string(), outcome.step.to_string())]
                    );
                }
                std::cmp::Ordering::Equal => {
                    assert!(matches!(outcome.status, Status::Failed(_)), "{outcome:?}");
                    // The failing step keeps what it recorded before it
                    // failed: the time of its command, or the fact of its
                    // check.
                    let keys: Vec<&str> =
                        outcome.facts.iter().map(|(key, _)| key.as_str()).collect();
                    assert!(keys == ["sh_ms"] || keys == ["seen"], "{outcome:?}");
                }
                std::cmp::Ordering::Greater => {
                    assert_eq!(outcome.status, Status::NotRun);
                    assert_eq!(outcome.duration, Duration::ZERO);
                    assert!(outcome.facts.is_empty());
                }
            }
        }
    }

    #[test]
    fn a_layout_failure_stops_the_check() {
        assert_fails_at("layout");
    }

    #[test]
    fn a_goldens_failure_stops_the_check() {
        assert_fails_at("goldens");
    }

    #[test]
    fn a_fetch_failure_stops_the_check() {
        assert_fails_at("fetch");
    }

    #[test]
    fn a_deps_failure_stops_the_check() {
        assert_fails_at("deps");
    }

    #[test]
    fn a_format_failure_stops_the_check() {
        assert_fails_at("fmt");
    }

    #[test]
    fn a_clippy_failure_stops_the_check() {
        assert_fails_at("clippy");
    }

    #[test]
    fn a_test_failure_stops_the_check() {
        assert_fails_at("test");
    }

    #[test]
    fn a_docs_failure_stops_the_check() {
        assert_fails_at("docs");
    }

    #[test]
    fn a_commits_failure_stops_the_check() {
        assert_fails_at("commits");
    }

    #[test]
    fn a_workflows_failure_fails_the_check_after_every_other_step() {
        assert_fails_at("workflows");
    }

    #[test]
    fn a_failing_step_keeps_the_facts_it_added() {
        let ran = Rc::new(RefCell::new(Vec::new()));
        let outcomes = run_steps(Path::new("."), &with_failure("docs", &ran));
        assert_eq!(outcomes[7].step, "docs");
        assert_eq!(
            outcomes[7].facts,
            [("seen".to_string(), "before failing".to_string())]
        );
        assert_eq!(
            outcomes[7].status,
            Status::Failed("forced failure".to_string())
        );
    }

    #[test]
    fn records_how_long_each_command_ran_even_when_it_fails() {
        let step = |script: &str| Step {
            name: "fmt",
            action: Action::Commands(
                [("first", "exit 0"), ("second", script)]
                    .map(|(name, script)| Cmd {
                        program: "sh".into(),
                        args: vec!["-c".into(), script.into()],
                        env: Vec::new(),
                        timing: format!("{name}_ms"),
                    })
                    .to_vec(),
            ),
        };
        for (script, passed) in [("exit 0", true), ("exit 3", false)] {
            let outcomes = run_steps(Path::new("."), &[step(script)]);
            assert_eq!(outcomes[0].status == Status::Passed, passed);
            let keys: Vec<&str> = outcomes[0]
                .facts
                .iter()
                .map(|(key, value)| {
                    assert!(value.parse::<u128>().is_ok(), "{value}");
                    key.as_str()
                })
                .collect();
            assert_eq!(keys, ["first_ms", "second_ms"]);
        }
    }

    /// The Cargo commands of `steps` after the fetch step that do not set
    /// the offline variable, the deps step standing for its metadata
    /// command.
    fn online_after_fetch(steps: &[Step]) -> Vec<String> {
        let fetch = steps
            .iter()
            .position(|step| step.name == "fetch")
            .expect("there is a fetch step");
        let mut online = Vec::new();
        for step in &steps[fetch + 1..] {
            let commands = match &step.action {
                Action::Commands(commands) => commands.clone(),
                Action::Internal(_) if step.name == "deps" => {
                    vec![deps::metadata_command("xtask", "aarch64-apple-darwin")]
                }
                Action::Internal(_) => continue,
            };
            online.extend(
                commands
                    .iter()
                    .filter(|cmd| {
                        !cmd.env
                            .iter()
                            .any(|(name, value)| (name.as_str(), value.as_str()) == OFFLINE)
                    })
                    .map(Cmd::shown),
            );
        }
        online
    }

    #[test]
    fn cargo_commands_after_the_fetch_step_run_offline() {
        assert_eq!(online_after_fetch(&steps()), Vec::<String>::new());
        let mut steps = steps();
        for step in &mut steps {
            if let (Action::Commands(commands), "clippy") = (&mut step.action, step.name) {
                commands.iter_mut().for_each(|cmd| cmd.env.clear());
            }
        }
        let online = online_after_fetch(&steps);
        assert_eq!(
            online.len(),
            WORKSPACES.len() + ORDINARY_PASSES.len() + FEATURE_PASSES.len() + PROBE_PASSES.len(),
            "{online:?}"
        );
        assert!(
            online.iter().all(|cmd| cmd.contains(" clippy ")),
            "{online:?}"
        );
    }

    #[test]
    fn a_command_step_passes_the_variables_of_its_commands() {
        // A variable that this process does not have reaches the command
        // only through the variables of the command, as the offline
        // variable reaches the Cargo commands after the fetch step.
        let step = |env: Vec<(String, String)>| Step {
            name: "fmt",
            action: Action::Commands(vec![Cmd {
                program: "sh".into(),
                args: vec!["-c".into(), "test \"$XTASK_CHECK_PROBE\" = set".into()],
                env,
                timing: "sh_ms".to_string(),
            }]),
        };
        let set = vec![("XTASK_CHECK_PROBE".to_string(), "set".to_string())];
        let outcomes = run_steps(Path::new("."), &[step(set)]);
        assert_eq!(outcomes[0].status, Status::Passed, "{outcomes:?}");
        let outcomes = run_steps(Path::new("."), &[step(Vec::new())]);
        assert!(
            matches!(outcomes[0].status, Status::Failed(_)),
            "{outcomes:?}"
        );
    }

    #[test]
    fn run_each_runs_every_command_and_records_each_time() {
        let cmd = |name: &str, script: &str| Cmd {
            program: "sh".into(),
            args: vec!["-c".into(), script.into()],
            env: vec![("NAME".to_string(), name.to_string())],
            timing: format!("{name}_ms"),
        };
        let commands = [
            cmd("first", "exit 101"),
            cmd("second", "test \"$NAME\" = second"),
            cmd("third", "echo \"$NAME failed\" >&2; exit 2"),
        ];
        let mut facts = Facts::new();
        let error = run_each(Path::new("."), &commands, &mut facts).unwrap_err();
        let failures: Vec<&str> = error.lines().collect();
        assert_eq!(
            failures,
            [
                "`NAME=first sh -c exit 101` exited with exit status: 101",
                "`NAME=third sh -c echo \"$NAME failed\" >&2; exit 2` exited with exit status: 2",
                "  third failed",
            ]
        );
        let keys: Vec<&str> = facts.iter().map(|(key, _)| key.as_str()).collect();
        assert_eq!(keys, ["first_ms", "second_ms", "third_ms"]);
    }

    #[test]
    fn every_step_records_each_fact_once() {
        // The receipt writes the facts of a step as the members of one JSON
        // object, which keeps one member per key, so a key recorded twice
        // would lose a value. The commits step finds its base in one of two
        // ways, chosen by the environment; its own tests check the keys of
        // both in a scratch repository.
        let root = crate::repo::root();
        for step in steps() {
            let action = match step.action {
                // A command that exits at once stands in for each Cargo
                // command and records its time under the same key.
                Action::Commands(commands) => Action::Commands(
                    commands
                        .into_iter()
                        .map(|cmd| Cmd {
                            program: "sh".into(),
                            args: vec!["-c".into(), "exit 0".into()],
                            env: Vec::new(),
                            timing: cmd.timing,
                        })
                        .collect(),
                ),
                // The checks of this crate run on this working copy and keep
                // their facts whether they pass or fail.
                Action::Internal(check) => Action::Internal(check),
            };
            let outcomes = run_steps(
                &root,
                &[Step {
                    name: step.name,
                    action,
                }],
            );
            let keys: Vec<&str> = outcomes[0]
                .facts
                .iter()
                .map(|(key, _)| key.as_str())
                .collect();
            let distinct: BTreeSet<&str> = keys.iter().copied().collect();
            assert_eq!(distinct.len(), keys.len(), "{}: {keys:?}", step.name);
        }
    }

    #[test]
    fn the_workflows_step_holds_the_jobs_to_their_form() {
        let mut tree = Tree::load(&crate::repo::root()).unwrap();
        assert_eq!(check_workflows_in(&tree, &mut Facts::new()), Ok(()));
        // A workflow that is well-formed, with one job of the check left out.
        let path = ".github/workflows/check.yml";
        let text = tree.text(path).unwrap().replace("display, ", "");
        tree.insert(path, Entry::File(text.into_bytes()));
        let problems = check_workflows_in(&tree, &mut Facts::new()).unwrap_err();
        assert!(problems.contains("starts `display` 0 times"), "{problems}");
    }

    #[test]
    fn a_failing_command_stops_the_later_commands_of_its_step() {
        let root = scratch("later-commands");
        let mark = |name: &str, script: &str| Cmd {
            program: "sh".into(),
            args: vec!["-c".into(), format!("touch {name}; {script}")],
            env: Vec::new(),
            timing: format!("{name}_ms"),
        };
        let step = Step {
            name: "test",
            action: Action::Commands(vec![
                mark("first", "exit 0"),
                mark("second", "exit 3"),
                mark("third", "exit 0"),
                mark("fourth", "exit 0"),
            ]),
        };
        let outcomes = run_steps(&root, &[step]);
        let ran = ["first", "second", "third", "fourth"].map(|name| root.join(name).exists());
        std::fs::remove_dir_all(&root).expect("remove the scratch directory");
        assert_eq!(ran, [true, true, false, false]);
        let Status::Failed(detail) = &outcomes[0].status else {
            panic!("the step fails: {outcomes:?}");
        };
        assert!(detail.contains("touch second"), "{detail}");
        let keys: Vec<&str> = outcomes[0].facts.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, ["first_ms", "second_ms"]);
    }

    #[test]
    fn command_timeout_is_300_seconds() {
        assert_eq!(COMMAND_TIMEOUT, Duration::from_secs(300));
    }

    #[test]
    fn commands_run_with_the_command_timeout() {
        assert_eq!(LIMIT.get(), COMMAND_TIMEOUT);
        // Both take it from there: a shorter one ends them.
        let cmd = Cmd {
            program: "sleep".into(),
            args: vec!["20".into()],
            env: Vec::new(),
            timing: "sleep_ms".to_string(),
        };
        LIMIT.set(Duration::from_millis(100));
        let ran = run_command(Path::new("."), &cmd);
        let captured = capture(Path::new("."), &cmd).map(|_| ());
        LIMIT.set(COMMAND_TIMEOUT);
        for result in [ran, captured] {
            let error = result.expect_err("it runs out of time");
            assert!(error.contains("timed out after 100ms"), "{error}");
        }
    }

    #[test]
    fn a_run_takes_the_steps_of_its_job_and_writes_its_receipt() {
        let dir = scratch("run");
        let path = dir.join("receipt.json");
        let root = crate::repo::root();
        for (job, status, result) in [
            (None, 0, "passed"),
            (Some("display"), 0, "passed"),
            (Some("desktop"), 3, "failed"),
        ] {
            let passed = run_with(&root, job, Some(&path), |_, asked| {
                assert_eq!(asked, job);
                Ok(vec![Step {
                    name: "test",
                    action: Action::Commands(vec![Cmd {
                        program: "sh".into(),
                        args: vec!["-c".into(), format!("exit {status}")],
                        env: Vec::new(),
                        timing: "exit_ms".to_string(),
                    }]),
                }])
            });
            assert_eq!(passed, status == 0, "{job:?}");
            let text = std::fs::read_to_string(&path).expect("the receipt is there");
            let receipt: serde_json::Value = serde_json::from_str(&text).expect("it is JSON");
            assert_eq!(receipt["job"].as_str(), job);
            assert_eq!(receipt["result"], result);
            std::fs::remove_file(&path).expect("remove the receipt");
        }
        // A job without steps passes nothing.
        assert!(!run_with(&root, Some("other"), Some(&path), |_, _| {
            Err("no such job".to_string())
        }));
        assert!(!path.exists());
        std::fs::remove_dir_all(&dir).expect("remove the scratch directory");
    }

    #[test]
    fn a_job_has_its_own_steps_and_the_whole_check_has_all() {
        let root = crate::repo::root();
        let shown = |steps: Vec<Step>| -> Vec<String> {
            let commands = |step: &Step| match &step.action {
                Action::Internal(_) => vec![step.name.to_string()],
                Action::Commands(commands) => commands.iter().map(Cmd::shown).collect(),
            };
            steps.iter().flat_map(commands).collect()
        };
        assert_eq!(shown(chosen(&root, None).unwrap()), shown(steps()));
        let mut seen = BTreeSet::new();
        for job in &jobs::JOBS {
            let steps = shown(chosen(&root, Some(job.name)).unwrap());
            assert_eq!(steps, shown(jobs::steps_of(&root, job.name).unwrap()));
            assert!(
                seen.insert(steps),
                "{} has the steps of another job",
                job.name
            );
        }
        assert!(chosen(&root, Some("other")).is_err());
        assert_eq!(run(root, Some("other"), None), ExitCode::FAILURE);
    }

    /// A new directory of this test process below the build directory.
    fn scratch(name: &str) -> PathBuf {
        let target = std::env::var_os("CARGO_TARGET_DIR")
            .filter(|dir| !dir.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| crate::repo::root().join("xtask").join("target"));
        let dir = target
            .join("tmp")
            .join(format!("xtask-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create the scratch directory");
        dir
    }

    /// The state of the process `id` as `ps` shows it; empty if there is none.
    fn state(id: &str) -> String {
        let output = Command::new("ps")
            .args(["-o", "stat=", "-p", id])
            .output()
            .expect("ps runs");
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    /// Whether the process `id` runs. One that has ended and that its parent
    /// has not waited for yet does not.
    fn runs(id: &str) -> bool {
        let state = state(id);
        !state.is_empty() && !state.starts_with('Z')
    }

    /// Whether `holds` is true at some time in the next five seconds.
    fn soon(holds: impl Fn() -> bool) -> bool {
        let started = Instant::now();
        loop {
            if holds() {
                return true;
            }
            if started.elapsed() > Duration::from_secs(5) {
                return false;
            }
        }
    }

    /// Whether the process `id`, which was killed, ends. The system may take a
    /// moment for one that is not a child of this process.
    fn ends(id: &str) -> bool {
        soon(|| !runs(id))
    }

    /// Whether the process `id`, which was told to stop, does.
    fn stops(id: &str) -> bool {
        soon(|| state(id).starts_with('T'))
    }

    /// A command that starts a process that starts another, as Cargo starts a
    /// test that starts a server; each writes its identity to a file, and
    /// the last one a line when it has.
    fn command_with_processes() -> Cmd {
        let script = "echo $$ > command
sh -c 'echo $$ > child; sh -c \"echo \\$\\$ > grandchild.new; mv grandchild.new grandchild; echo ready; exec sleep 60\" & wait' &
wait";
        Cmd {
            program: "sh".into(),
            args: vec!["-c".into(), script.into()],
            env: Vec::new(),
            timing: "tree_ms".to_string(),
        }
    }

    #[test]
    fn a_process_that_was_found_ends_also_when_its_parent_is_gone() {
        let root = scratch("lost-process");
        let cmd = command_with_processes();
        let mut child = Command::new(&cmd.program)
            .args(&cmd.args)
            .current_dir(&root)
            .stdout(Stdio::piped())
            .spawn()
            .expect("the command starts");
        let mut ready = [0; 6];
        let output = child.stdout.as_mut().expect("the output is piped");
        output
            .read_exact(&mut ready)
            .expect("the last process says so");
        assert_eq!(&ready, b"ready\n");
        let id = std::fs::read_to_string(root.join("grandchild")).expect("the last process ran");
        let id = id.trim();
        // The first list has it below the command, the later ones do not. At
        // the second, every process found has stopped, so it starts no other.
        let looks = Cell::new(0);
        let stopped = RefCell::new(Vec::new());
        let missed = end(&mut child, || {
            looks.set(looks.get() + 1);
            if looks.get() == 2 {
                // A failure here would leave the processes stopped.
                let ids = ["command", "child", "grandchild"]
                    .map(|file| std::fs::read_to_string(root.join(file)).unwrap_or_default());
                *stopped.borrow_mut() = ids.map(|id| stops(id.trim())).to_vec();
            }
            let listed = listed_processes()?;
            let lines = listed
                .lines()
                .filter(|line| looks.get() == 1 || line.split_whitespace().next() != Some(id));
            Some(lines.collect::<Vec<_>>().join("\n"))
        });
        assert_eq!((missed, looks.get()), ("", 2));
        assert_eq!(*stopped.borrow(), [true; 3]);
        assert!(ends(id));
        std::fs::remove_dir_all(&root).expect("remove the scratch directory");
    }

    #[test]
    fn without_a_list_of_processes_the_command_ends_and_the_error_says_so() {
        let mut child = Command::new("sleep")
            .arg("60")
            .spawn()
            .expect("the command starts");
        let missed = end(&mut child, || None);
        assert!(missed.contains("could not be listed"), "{missed}");
        assert!(!runs(&child.id().to_string()));
    }

    #[test]
    fn a_command_that_keeps_starting_processes_ends_and_the_error_says_so() {
        let sleep = || Command::new("sleep").arg("60").spawn().expect("it starts");
        let mut child = sleep();
        let above = child.id();
        // Each look finds one more process below the command.
        let others = RefCell::new(Vec::new());
        let missed = end(&mut child, || {
            let mut others = others.borrow_mut();
            others.push(sleep());
            let lines = others
                .iter()
                .map(|other| format!("{} {above}\n", other.id()));
            Some(lines.collect())
        });
        assert!(missed.contains("kept starting processes"), "{missed}");
        assert_eq!(others.borrow().len(), MOST_LOOKS);
        for mut other in others.into_inner() {
            let status = other.wait().expect("it is a child of this process");
            assert!(!status.success());
        }
        assert!(!runs(&above.to_string()));
    }

    #[test]
    fn a_process_tree_has_everything_below_its_roots() {
        // 1 starts 2 and 5, 2 starts 3, 3 starts 4; 7 is below another.
        let listed =
            "    1     0\n    2     1\n    4     3\n    3     2\n    5     1\n    7     6\nps\n";
        assert_eq!(process_tree(listed, &[2]), [2, 3, 4]);
        assert_eq!(process_tree(listed, &[2, 7, 3]), [2, 7, 3, 4]);
        assert_eq!(process_tree(listed, &[9]), [9]);
        assert_eq!(process_tree("", &[2]), [2]);
    }

    #[test]
    fn a_timeout_ends_every_process_that_the_command_started() {
        let root = scratch("process-tree");
        let cmd = command_with_processes();
        type Run = fn(&Path, &Cmd, Duration) -> Result<(), String>;
        let runs_of: [(&str, Run); 2] = [
            ("run", run_command_with_timeout),
            ("capture", |root, cmd, timeout| {
                capture_with_timeout(root, cmd, timeout).map(|_| ())
            }),
        ];
        for (name, run) in runs_of {
            for file in ["command", "child", "grandchild"] {
                let _ = std::fs::remove_file(root.join(file));
            }
            let error = run(&root, &cmd, Duration::from_secs(2)).expect_err("it times out");
            assert!(error.contains("timed out"), "{name}: {error}");
            for file in ["command", "child", "grandchild"] {
                let id = std::fs::read_to_string(root.join(file)).expect("each process ran");
                assert!(ends(id.trim()), "{name}: the {file} still runs");
            }
        }
        std::fs::remove_dir_all(&root).expect("remove the scratch directory");
        // The test sees a process that runs.
        assert!(runs(&std::process::id().to_string()));
    }

    #[test]
    fn run_command_with_timeout_kills_a_hanging_command() {
        let cmd = Cmd {
            program: "sh".into(),
            args: vec!["-c".into(), "while :; do :; done".into()],
            env: Vec::new(),
            timing: "hang_ms".to_string(),
        };
        let started = Instant::now();
        let err = run_command_with_timeout(Path::new("."), &cmd, Duration::from_millis(120))
            .expect_err("hanging command must time out");
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "timeout took too long: {:?}",
            started.elapsed()
        );
        assert!(
            err.contains("timed out")
                && err.contains("120ms")
                && err.contains("while :; do :; done"),
            "unexpected timeout error: {err}"
        );
    }

    #[test]
    fn capture_with_timeout_kills_a_hanging_command_without_pipe_deadlock() {
        let cmd = Cmd {
            program: "sh".into(),
            args: vec![
                "-c".into(),
                "echo out-line; echo err-line >&2; while :; do :; done".into(),
            ],
            env: Vec::new(),
            timing: "hang_capture_ms".to_string(),
        };
        let started = Instant::now();
        let err = capture_with_timeout(Path::new("."), &cmd, Duration::from_millis(120))
            .expect_err("hanging captured command must time out");
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "capture timeout took too long: {:?}",
            started.elapsed()
        );
        assert!(
            err.contains("timed out") && err.contains("120ms"),
            "unexpected capture timeout error: {err}"
        );
    }

    #[test]
    fn capture_with_timeout_drains_large_stdout_and_stderr_without_deadlock() {
        let cmd = Cmd {
            program: "sh".into(),
            args: vec![
                "-c".into(),
                "i=0; while [ $i -lt 512 ]; do printf '0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\n'; printf 'eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee\n' >&2; i=$((i+1)); done".into(),
            ],
            env: Vec::new(),
            timing: "large_capture_ms".to_string(),
        };
        let out = capture_with_timeout(Path::new("."), &cmd, Duration::from_secs(10))
            .expect("large output succeeds without deadlock");
        assert!(out.len() >= 80_000, "got {} bytes", out.len());
    }

    #[test]
    fn capture_with_timeout_returns_promptly_when_a_lost_process_holds_pipes_open() {
        // The parent of `sleep` has ended, so `sleep` is not found below the
        // command and holds the pipes when the command has ended.
        let cmd = Cmd {
            program: "sh".into(),
            args: vec![
                "-c".into(),
                "sh -c 'sleep 10 &'; while :; do :; done".into(),
            ],
            env: Vec::new(),
            timing: "lost_timeout_ms".to_string(),
        };
        let started = Instant::now();
        let err = capture_with_timeout(Path::new("."), &cmd, Duration::from_millis(500))
            .expect_err("it runs out of time");
        let elapsed = started.elapsed();
        assert!(
            elapsed < Duration::from_secs(5),
            "capture_with_timeout waited for the pipes: {elapsed:?}"
        );
        assert!(err.contains("timed out"), "unexpected error: {err}");
    }

    #[test]
    fn capture_with_timeout_sets_stdin_to_null() {
        let cmd = Cmd {
            program: "sh".into(),
            args: vec!["-c".into(), "cat".into()],
            env: Vec::new(),
            timing: "stdin_null_ms".to_string(),
        };
        let out = capture_with_timeout(Path::new("."), &cmd, Duration::from_secs(2))
            .expect("cat with null stdin must receive immediate EOF");
        assert!(out.is_empty());
    }
}
