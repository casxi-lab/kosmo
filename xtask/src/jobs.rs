//! The jobs that CI splits the check into, each on a runner of its own.
//!
//! [`JOBS`] gives every internal step and every command of
//! [`check::steps`](crate::check::steps) to one job, and
//! `cargo xtask check --job <name>` runs only what that job has, in the order
//! of the whole check. The step `fetch` is the one exception: it alone uses
//! the network, so every job that runs Cargo offline has it, and runs it
//! before the first such command.
//!
//! A command that no job has, or a job that the workflow does not start,
//! would leave tests out of the check without a failure. So before its first
//! step, a run of one job compares the table with the steps, the parts of a
//! split test command with each other, and the workflow with the table: a job
//! fails even when what is missing is the job that would have tested this
//! file. The `workflows` step of the whole check compares the workflow too.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::check::{self, Action, Cmd, Step};
use crate::repo::Tree;
use crate::{
    layout,
    workflows::{self, Held, Runs, Split},
};

/// A job of the check.
#[derive(Debug, Clone, Copy)]
pub struct Job {
    pub name: &'static str,
    /// The internal steps that it runs.
    pub steps: &'static [&'static str],
    /// The commands that it runs, as `(step, facts)`: each is named by the
    /// fact under which the receipt records its duration, without `_ms`.
    pub commands: &'static [(&'static str, &'static [&'static str])],
    /// What the workflow runs in this job besides the check: the whole script
    /// of a step.
    pub in_workflow: &'static [&'static str],
}

/// The jobs: one for the repository and its tool, and one for each product
/// workspace. The workspaces have a build directory each, so little is built
/// in more than one job: the tool itself, and the display server, which the
/// tests of `framework` and `desktop` build.
pub const JOBS: [Job; 4] = [
    Job {
        name: "repository",
        steps: &[
            "layout",
            "goldens",
            "fetch",
            "deps",
            "docs",
            "commits",
            "workflows",
        ],
        commands: &[
            ("fmt", &["xtask", "display", "framework", "desktop"]),
            ("clippy", &["xtask"]),
            ("test", &["xtask"]),
        ],
        in_workflow: &[],
    },
    Job {
        name: "display",
        steps: &["fetch"],
        commands: &[
            (
                "clippy",
                &[
                    "display",
                    "kosmo-server_test-capture",
                    "display_call-probes",
                ],
            ),
            (
                "test",
                &[
                    "display",
                    "kosmo-server_test-capture",
                    "display_call-probes",
                ],
            ),
        ],
        in_workflow: &[
            "CARGO_NET_OFFLINE=true xvfb-run -a -s \"-screen 0 800x480x24\" \
             cargo test --locked --offline --manifest-path display/Cargo.toml \
             -p kosmo-server-host --test d3_xvfb_smoke -- --ignored --nocapture",
        ],
    },
    Job {
        name: "framework",
        steps: &["fetch"],
        commands: &[
            (
                "clippy",
                &[
                    "framework",
                    "framework_without_kosmo-testkit",
                    "kosmo-backend-headless_test-hooks",
                    "kosmo-backend-display_test-hooks",
                    "framework_call-probes",
                ],
            ),
            (
                "test",
                &[
                    "framework_build",
                    "framework_first",
                    "framework_second",
                    "framework_doc",
                    "kosmo-backend-headless_test-hooks",
                    "kosmo-backend-display_test-hooks",
                    "framework_call-probes",
                ],
            ),
        ],
        in_workflow: &[],
    },
    Job {
        name: "desktop",
        steps: &["fetch"],
        commands: &[
            ("clippy", &["desktop", "desktop_call-probes"]),
            (
                "test",
                &[
                    "desktop",
                    "desktop_call-probes_build",
                    "desktop_call-probes_first",
                    "desktop_call-probes_second",
                    "desktop_call-probes_doc",
                ],
            ),
        ],
        in_workflow: &[],
    },
];

/// The step that every job with an offline Cargo command runs.
const FETCH: &str = "fetch";

/// The internal step that runs Cargo offline.
const DEPS: &str = "deps";

/// The workflow that runs the jobs.
const WORKFLOW: &str = ".github/workflows/check.yml";

/// The steps of the job `name`, once the jobs, the parts of the tests and the
/// workflow in `root` have been checked.
pub fn steps_of(root: &Path, name: &str) -> Result<Vec<Step>, String> {
    steps_in(&Tree::load(root)?, check::steps(), name)
}

/// The part of `steps` that the job `name` runs, or every problem of the split
/// of `steps` with the files of `tree`.
fn steps_in(tree: &Tree, steps: Vec<Step>, name: &str) -> Result<Vec<Step>, String> {
    let Some(job) = JOBS.iter().find(|job| job.name == name) else {
        let names = JOBS.map(|job| job.name).join(", ");
        return Err(format!(
            "`{name}` is not a job of the check; the jobs are {names}"
        ));
    };
    let mut problems = job_problems(&steps, &JOBS);
    problems.extend(part_problems(&steps, tree));
    problems.extend(workflow_problems(tree));
    if problems.is_empty() {
        Ok(select(job, steps))
    } else {
        Err(problems.join("\n"))
    }
}

/// The part of `steps` that `job` runs, in the same order.
fn select(job: &Job, steps: Vec<Step>) -> Vec<Step> {
    let has = |step: &str, cmd: &Cmd| {
        job.commands
            .iter()
            .any(|(of, names)| *of == step && names.contains(&fact(cmd)))
    };
    steps
        .into_iter()
        .filter_map(|Step { name, action }| {
            let action = match action {
                Action::Internal(check) => {
                    job.steps.contains(&name).then_some(Action::Internal(check))
                }
                Action::Commands(mut commands) => {
                    commands.retain(|cmd| has(name, cmd));
                    (!commands.is_empty()).then_some(Action::Commands(commands))
                }
            };
            action.map(|action| Step { name, action })
        })
        .collect()
}

/// The name that the job table gives a command: the fact of its duration
/// without the unit.
fn fact(cmd: &Cmd) -> &str {
    cmd.timing.strip_suffix("_ms").unwrap_or(&cmd.timing)
}

/// Every internal step and every command of `steps` that not exactly one of
/// `jobs` runs, everything that a job lists and `steps` does not have, and
/// every job that runs Cargo offline without fetching first, or fetches for
/// nothing.
fn job_problems(steps: &[Step], jobs: &[Job]) -> Vec<String> {
    let mut problems = Vec::new();
    // The jobs that list each entry, an entry listed twice counting twice.
    let mut listed: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for job in jobs {
        for step in job.steps {
            listed.entry(step.to_string()).or_default().push(job.name);
        }
        for (step, names) in job.commands {
            for name in *names {
                listed
                    .entry(format!("{step} of {name}"))
                    .or_default()
                    .push(job.name);
            }
        }
        let offline = !job.commands.is_empty() || job.steps.contains(&DEPS);
        match (offline, job.steps.contains(&FETCH)) {
            (true, false) => problems.push(format!(
                "job {}: runs Cargo offline without the step {FETCH}",
                job.name
            )),
            (false, true) => problems.push(format!(
                "job {}: has the step {FETCH} but runs no Cargo command after it",
                job.name
            )),
            _ => {}
        }
        if jobs.iter().filter(|other| other.name == job.name).count() > 1 {
            problems.push(format!("job {}: the name occurs twice", job.name));
        }
    }
    for step in steps {
        let entries = match &step.action {
            Action::Internal(_) => vec![step.name.to_string()],
            Action::Commands(commands) => commands
                .iter()
                .map(|cmd| format!("{} of {}", step.name, fact(cmd)))
                .collect(),
        };
        for entry in entries {
            match listed.remove(&entry).as_deref() {
                None => problems.push(format!("no job of the check runs {entry}")),
                Some([_]) => {}
                Some(_) if entry == FETCH => {}
                Some(several) => problems.push(format!(
                    "more than one job of the check runs {entry}: {}",
                    several.join(", ")
                )),
            }
        }
    }
    problems.extend(listed.into_iter().map(|(entry, jobs)| {
        format!(
            "job {}: lists {entry}, which the check does not have",
            jobs.join(", ")
        )
    }));
    problems
}

/// The arguments of `cargo test` that choose what it runs, each with whether
/// a value follows it.
const CHOICES: [(&str, bool); 5] = [
    ("--lib", false),
    ("--bins", false),
    ("--doc", false),
    ("--no-run", false),
    ("--test", true),
];

/// An argument that chooses what a test command runs, with its value or an
/// empty one.
type Choice<'a> = (&'a str, &'a str);

/// What a `cargo test` command is without the arguments that choose what it
/// runs, and those arguments.
fn split_args(cmd: &Cmd) -> (Vec<&str>, Vec<Choice<'_>>) {
    let (mut rest, mut choices) = (Vec::new(), Vec::new());
    let mut args = cmd.args.iter().map(String::as_str);
    while let Some(arg) = args.next() {
        match CHOICES.iter().find(|(choice, _)| *choice == arg) {
            Some((choice, true)) => choices.push((*choice, args.next().unwrap_or_default())),
            Some((choice, false)) => choices.push((*choice, "")),
            None => rest.push(arg),
        }
    }
    (rest, choices)
}

/// Whether `cargo test --test <pattern>` runs the integration test `name`.
/// Only the patterns that a part needs are read: characters and classes such
/// as `[a-cx]` and `[!a-c]`, and one `*` at the end.
fn pattern_has(pattern: &str, name: &str) -> Option<bool> {
    let mut rest = pattern.strip_suffix('*')?;
    let mut name = name.chars();
    let mut has = true;
    while let Some(first) = rest.chars().next() {
        let next = name.next();
        if first == '[' {
            let (class, after) = rest[1..].split_once(']')?;
            let (class, inside) = match class.strip_prefix('!') {
                Some(class) => (class, false),
                None => (class, true),
            };
            has &= class_has(class, next)? == inside && next.is_some();
            rest = after;
        } else if "]*?".contains(first) {
            return None;
        } else {
            has &= next == Some(first);
            rest = &rest[first.len_utf8()..];
        }
    }
    Some(has)
}

/// Whether the class between brackets has `character`.
fn class_has(class: &str, character: Option<char>) -> Option<bool> {
    let class: Vec<char> = class.chars().collect();
    let (mut at, mut has) = (0, false);
    while let Some(&from) = class.get(at) {
        let range = class.get(at + 1) == Some(&'-');
        let to = if range { *class.get(at + 2)? } else { from };
        if from == '-' || to == '-' || "[!".contains(from) || from > to {
            return None;
        }
        has |= character.is_some_and(|character| (from..=to).contains(&character));
        at += if range { 3 } else { 1 };
    }
    (at > 0).then_some(has)
}

/// The tracked integration tests of the crates of `workspace`, as
/// `(name, runs)`: how many parts of a split command have to run it, none if
/// it requires a feature that only a command of its own turns on.
fn integration_tests(tree: &Tree, workspace: &str) -> Result<BTreeSet<(String, usize)>, String> {
    let tests = layout::integration_tests_of(tree, workspace)?;
    Ok(tests
        .into_iter()
        .map(|(krate, test)| {
            let of_its_own = layout::ALLOWED_TEST_REQUIRED_FEATURES
                .iter()
                .any(|(of, name, _)| (*of, *name) == (krate.as_str(), test.as_str()));
            (test, usize::from(!of_its_own))
        })
        .collect())
}

/// Every kind of test, and every tracked integration test, that the parts of a
/// split test command run not at all or more than once. The commands of the
/// step `test` that differ only in what they choose are the parts of one. A
/// command that names its tests one by one is no part:
/// `check::PROBE_TEST_TARGETS` and `check::FEATURE_TEST_TARGETS` narrow those,
/// and the layout step checks them. That step also refuses an example or a
/// benchmark with tests, which no part would run.
fn part_problems(steps: &[Step], tree: &Tree) -> Vec<String> {
    let commands = steps
        .iter()
        .filter(|step| step.name == "test")
        .flat_map(|step| match &step.action {
            Action::Commands(commands) => commands.as_slice(),
            Action::Internal(_) => &[],
        });
    let mut wholes: BTreeMap<Vec<&str>, Vec<Vec<Choice<'_>>>> = BTreeMap::new();
    for cmd in commands {
        let (rest, choices) = split_args(cmd);
        wholes.entry(rest).or_default().push(choices);
    }
    let mut problems = Vec::new();
    for (whole, parts) in wholes {
        let shown = whole.join(" ");
        let named =
            |choice: &Choice<'_>| choice.0 == "--test" && !choice.1.contains(['[', '*', '?']);
        if parts.len() == 1 && (parts[0].is_empty() || parts[0].iter().all(named)) {
            continue;
        }
        let runs: Vec<&Vec<Choice<'_>>> = parts
            .iter()
            .filter(|part| !part.iter().any(|(choice, _)| *choice == "--no-run"))
            .collect();
        for (_, pattern) in runs
            .iter()
            .copied()
            .flatten()
            .filter(|(c, _)| *c == "--test")
        {
            if pattern_has(pattern, "").is_none() {
                problems.push(format!(
                    "`{shown}`: a part runs `--test {pattern}`; a pattern of SPLIT_TESTS in xtask/src/check.rs has characters and classes such as `[a-cx]` and `[!a-c]`, and one `*` at the end"
                ));
            }
        }
        // How many times the parts run what `has` finds in one choice; a part
        // without a choice runs everything.
        let count = |has: &dyn Fn(&Choice<'_>) -> bool| {
            runs.iter()
                .map(|part| {
                    if part.is_empty() {
                        1
                    } else {
                        part.iter().filter(|choice| has(choice)).count()
                    }
                })
                .sum::<usize>()
        };
        for (tests, choice) in [
            ("the unit tests of the libraries", "--lib"),
            ("the unit tests of the programs", "--bins"),
            ("the documentation tests", "--doc"),
        ] {
            match count(&|(chosen, _)| *chosen == choice) {
                0 => problems.push(format!("`{shown}`: no part runs {tests}")),
                1 => {}
                _ => problems.push(format!("`{shown}`: more than one part runs {tests}")),
            }
        }
        let tests = whole
            .iter()
            .skip_while(|arg| **arg != "--manifest-path")
            .nth(1)
            .and_then(|manifest| manifest.strip_suffix("/Cargo.toml"))
            .map_or_else(
                || Ok(BTreeSet::new()),
                |workspace| integration_tests(tree, workspace),
            )
            .unwrap_or_else(|problem| {
                problems.push(format!("`{shown}`: {problem}"));
                BTreeSet::new()
            });
        if tests.is_empty() {
            problems.push(format!("`{shown}`: no integration test of it is tracked"));
        }
        for (test, runs) in tests {
            let found = count(&|(chosen, pattern)| {
                *chosen == "--test" && pattern_has(pattern, &test) == Some(true)
            });
            if found == runs {
                continue;
            }
            problems.push(match (found, runs) {
                (0, _) => format!(
                    "`{shown}`: no part runs the integration test {test}; change the patterns of SPLIT_TESTS in xtask/src/check.rs"
                ),
                (_, 0) => format!(
                    "`{shown}`: a part runs the integration test {test}, which requires a feature that the command does not turn on; change the patterns of SPLIT_TESTS in xtask/src/check.rs"
                ),
                _ => format!(
                    "`{shown}`: more than one part runs the integration test {test}; change the patterns of SPLIT_TESTS in xtask/src/check.rs"
                ),
            });
        }
    }
    problems
}

/// Every way in which the tracked workflow does not run each of [`JOBS`], or
/// could let the required job pass without all of them.
pub fn workflow_problems(tree: &Tree) -> Vec<String> {
    workflows::check_split(tree.contents(), &split(&JOBS))
}

/// What the workflow has to run for `jobs`.
fn split(jobs: &[Job]) -> Split {
    let script = |script, condition, inputs| Held {
        runs: Runs::Script(script),
        condition,
        inputs,
    };
    let action = |action, condition, inputs| Held {
        runs: Runs::Action(action),
        condition,
        inputs,
    };
    let mut steps = vec![
        action(
            "actions/checkout",
            None,
            vec![
                (
                    "ref",
                    "${{ github.event.pull_request.head.sha || github.sha }}",
                ),
                ("fetch-depth", "0"),
                ("persist-credentials", "false"),
            ],
        ),
        script("rustup toolchain install", None, Vec::new()),
        script(
            "cargo xtask check --job ${{ matrix.job }} --receipt artifacts/check-receipt.json",
            None,
            vec![(
                "CHECK_BASE",
                "${{ github.event.pull_request.base.sha || github.event.before }}",
            )],
        ),
        action(
            "actions/upload-artifact",
            Some("${{ always() }}".to_string()),
            vec![
                (
                    "name",
                    "check-receipt-${{ matrix.job }}-${{ github.event.pull_request.head.sha || github.sha }}-${{ github.run_attempt }}",
                ),
                ("path", "artifacts/check-receipt.json"),
                ("if-no-files-found", "error"),
            ],
        ),
    ];
    for job in jobs {
        for text in job.in_workflow {
            steps.push(script(text, Some(workflows::only_in(job.name)), Vec::new()));
        }
    }
    Split {
        path: WORKFLOW,
        required: ["cargo xtask", "check"],
        name: "cargo xtask check --job ${{ matrix.job }}",
        parts: jobs.iter().map(|job| job.name).collect(),
        steps,
    }
}

#[cfg(test)]
mod tests;
