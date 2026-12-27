use super::*;
use crate::check::{Facts, OFFLINE, Status, run_steps};
use crate::repo::Entry;

/// The names of what `steps` run: an internal step, or `<step> of <fact>`.
fn entries(steps: &[Step]) -> Vec<String> {
    steps
        .iter()
        .flat_map(|step| match &step.action {
            Action::Internal(_) => vec![step.name.to_string()],
            Action::Commands(commands) => commands
                .iter()
                .map(|cmd| format!("{} of {}", step.name, fact(cmd)))
                .collect(),
        })
        .collect()
}

fn job(name: &str) -> Job {
    *JOBS.iter().find(|job| job.name == name).unwrap()
}

/// `JOBS` with the job `name` replaced.
fn with_job(name: &str, change: impl FnOnce(&mut Job)) -> Vec<Job> {
    let mut jobs = JOBS.to_vec();
    change(jobs.iter_mut().find(|job| job.name == name).unwrap());
    jobs
}

/// The one problem of `problems`.
fn one(problems: Vec<String>) -> String {
    let [problem] = &problems[..] else {
        panic!("one problem: {problems:?}");
    };
    problem.clone()
}

#[test]
fn every_command_and_internal_step_has_one_job() {
    assert_eq!(job_problems(&check::steps(), &JOBS), Vec::<String>::new());
    // Counted once more without the rule: what the jobs run together is what
    // the whole check runs, and only the fetch step is there more than once.
    let mut together: Vec<String> = JOBS
        .iter()
        .flat_map(|job| entries(&select(job, check::steps())))
        .filter(|entry| entry != FETCH)
        .collect();
    let mut whole = entries(&check::steps());
    whole.retain(|entry| entry != FETCH);
    together.sort();
    whole.sort();
    assert_eq!(together, whole);
}

#[test]
fn a_command_without_a_job_is_a_problem() {
    let jobs = with_job("display", |job| {
        job.commands = &[(
            "clippy",
            &[
                "display",
                "kosmo-server_test-capture",
                "display_call-probes",
            ],
        )];
    });
    let problems = job_problems(&check::steps(), &jobs);
    assert_eq!(
        problems,
        [
            "no job of the check runs test of display",
            "no job of the check runs test of kosmo-server_test-capture",
            "no job of the check runs test of display_call-probes",
        ]
    );
    // A command that is new in the check and in no job yet.
    let mut steps = check::steps();
    for step in &mut steps {
        if let (Action::Commands(commands), "test") = (&mut step.action, step.name) {
            let mut new = commands[0].clone();
            new.timing = "sample_ms".to_string();
            commands.push(new);
        }
    }
    assert_eq!(
        one(job_problems(&steps, &JOBS)),
        "no job of the check runs test of sample"
    );
}

#[test]
fn a_command_with_two_jobs_is_a_problem() {
    let jobs = with_job("desktop", |job| {
        job.commands = &[
            ("clippy", &["desktop", "desktop_call-probes"]),
            (
                "test",
                &[
                    "display",
                    "desktop",
                    "desktop_call-probes_build",
                    "desktop_call-probes_first",
                    "desktop_call-probes_second",
                    "desktop_call-probes_doc",
                ],
            ),
        ];
    });
    assert_eq!(
        one(job_problems(&check::steps(), &jobs)),
        "more than one job of the check runs test of display: display, desktop"
    );
}

#[test]
fn an_internal_step_without_a_job_or_with_two_is_a_problem() {
    let without = with_job("repository", |job| {
        job.steps = &["layout", "goldens", "fetch", "deps", "docs", "workflows"];
    });
    assert_eq!(
        one(job_problems(&check::steps(), &without)),
        "no job of the check runs commits"
    );
    let again = with_job("framework", |job| job.steps = &["fetch", "goldens"]);
    assert_eq!(
        one(job_problems(&check::steps(), &again)),
        "more than one job of the check runs goldens: repository, framework"
    );
}

#[test]
fn a_job_that_runs_cargo_offline_fetches_first() {
    for name in JOBS.map(|job| job.name) {
        let jobs = with_job(name, |job| {
            job.steps = match name {
                "repository" => &["layout", "goldens", "deps", "docs", "commits", "workflows"],
                _ => &[],
            };
        });
        assert_eq!(
            one(job_problems(&check::steps(), &jobs)),
            format!("job {name}: runs Cargo offline without the step fetch")
        );
        // In the job as it is, nothing offline comes before the fetch step.
        let steps = select(&job(name), check::steps());
        let fetch = steps.iter().position(|step| step.name == FETCH).unwrap();
        for step in &steps[..fetch] {
            assert!(matches!(step.action, Action::Internal(_)), "{}", step.name);
            assert_ne!(step.name, DEPS);
        }
    }
    let mut jobs = JOBS.to_vec();
    let docs = with_job("repository", |job| {
        job.steps = &["layout", "goldens", "fetch", "deps", "commits", "workflows"];
    });
    jobs[0] = docs[0];
    jobs.push(Job {
        name: "docs",
        steps: &["fetch", "docs"],
        commands: &[],
        in_workflow: &[],
    });
    assert_eq!(
        one(job_problems(&check::steps(), &jobs)),
        "job docs: has the step fetch but runs no Cargo command after it"
    );
}

#[test]
fn what_the_check_does_not_have_and_a_repeated_name_are_problems() {
    let jobs = with_job("display", |job| job.steps = &["fetch", "format"]);
    assert_eq!(
        one(job_problems(&check::steps(), &jobs)),
        "job display: lists format, which the check does not have"
    );
    let jobs = with_job("display", |job| job.name = "desktop");
    let problems = job_problems(&check::steps(), &jobs);
    assert_eq!(problems, ["job desktop: the name occurs twice"; 2]);
}

#[test]
fn a_job_runs_its_part_in_the_order_of_the_check() {
    let whole = entries(&check::steps());
    for job in &JOBS {
        let part = entries(&select(job, check::steps()));
        let places: Vec<usize> = part
            .iter()
            .map(|entry| whole.iter().position(|other| other == entry).unwrap())
            .collect();
        assert!(places.is_sorted(), "{}: {part:?}", job.name);
        assert!(!part.is_empty(), "{}", job.name);
    }
    assert_eq!(
        entries(&select(&job("desktop"), check::steps())),
        [
            "fetch",
            "clippy of desktop",
            "clippy of desktop_call-probes",
            "test of desktop",
            "test of desktop_call-probes_build",
            "test of desktop_call-probes_first",
            "test of desktop_call-probes_second",
            "test of desktop_call-probes_doc",
        ]
    );
}

#[test]
fn a_job_runs_only_its_part() {
    // Each command replaced by one that records its name.
    let recording: Vec<Step> = check::steps()
        .into_iter()
        .map(|Step { name, action }| {
            let action = match action {
                Action::Internal(_) => Action::Internal(Box::new(|_, facts: &mut Facts| {
                    facts.push(("internal".to_string(), String::new()));
                    Ok(())
                })),
                Action::Commands(mut commands) => {
                    for cmd in &mut commands {
                        assert!(cmd.env.iter().any(|(name, _)| name == OFFLINE.0));
                        cmd.program = "sh".into();
                        cmd.args = vec!["-c".into(), "exit 0".into()];
                    }
                    Action::Commands(commands)
                }
            };
            Step { name, action }
        })
        .collect();
    let outcomes = run_steps(Path::new("."), &select(&job("display"), recording));
    assert!(
        outcomes
            .iter()
            .all(|outcome| outcome.status == Status::Passed)
    );
    let ran: Vec<(&str, Vec<&str>)> = outcomes
        .iter()
        .map(|outcome| {
            let facts = outcome.facts.iter().map(|(fact, _)| fact.as_str());
            (outcome.step, facts.collect())
        })
        .collect();
    let commands = vec![
        "display_ms",
        "kosmo-server_test-capture_ms",
        "display_call-probes_ms",
    ];
    assert_eq!(
        ran,
        [
            ("fetch", vec!["internal"]),
            ("clippy", commands.clone()),
            ("test", commands),
        ]
    );
}

#[test]
fn an_unknown_job_is_refused() {
    let root = crate::repo::root();
    let refused = |name: &str| steps_of(&root, name).map(|_| ()).unwrap_err();
    assert_eq!(
        refused("framwork"),
        "`framwork` is not a job of the check; the jobs are repository, display, framework, desktop"
    );
    for name in ["", "Display", "display framework"] {
        assert!(
            refused(name).contains("is not a job of the check"),
            "{name}"
        );
    }
    for job in &JOBS {
        let steps = steps_of(&root, job.name).unwrap();
        assert_eq!(entries(&steps), entries(&select(job, check::steps())));
    }
}

#[test]
fn no_job_runs_while_something_is_left_out() {
    // Every job refuses to start, also those that have nothing to do with it.
    let refused = |tree: &Tree, steps: fn() -> Vec<Step>, problem: &str| {
        for job in &JOBS {
            let problems = steps_in(tree, steps(), job.name).map(|_| ()).unwrap_err();
            assert_eq!(problems, problem, "{}", job.name);
        }
    };
    let whole = tree();
    refused(
        &whole,
        || {
            with_tests(|commands| {
                let mut new = commands[0].clone();
                new.timing = "sample_ms".to_string();
                new.args = vec!["test".to_string()];
                commands.push(new);
            })
        },
        "no job of the check runs test of sample",
    );
    let mut files = tree();
    files.insert("framework/ui/tests/traces.rs", Entry::File(Vec::new()));
    refused(
        &files,
        check::steps,
        &format!("{FRAMEWORK}: no part runs the integration test traces{CHANGE}"),
    );
    let mut files = tree();
    files.insert(WORKFLOW, Entry::File(Vec::new()));
    let problem = one(workflow_problems(&files));
    refused(&files, check::steps, &problem);
}

/// The steps of the check with `change` made to the commands of the `test`
/// step.
fn with_tests(change: impl FnOnce(&mut Vec<Cmd>)) -> Vec<Step> {
    let mut steps = check::steps();
    for step in &mut steps {
        if let (Action::Commands(commands), "test") = (&mut step.action, step.name) {
            change(commands);
            break;
        }
    }
    steps
}

fn named<'a>(commands: &'a mut [Cmd], name: &str) -> &'a mut Cmd {
    commands.iter_mut().find(|cmd| fact(cmd) == name).unwrap()
}

/// The command whose parts `framework_…` are.
const FRAMEWORK: &str = "`test --workspace --locked --manifest-path framework/Cargo.toml`";

/// What a problem of the patterns says to do.
const CHANGE: &str = "; change the patterns of SPLIT_TESTS in xtask/src/check.rs";

#[test]
fn the_parts_of_a_split_command_run_every_test_once() {
    assert_eq!(
        part_problems(&check::steps(), &tree()),
        Vec::<String>::new()
    );
}

#[test]
fn a_test_that_no_part_runs_is_a_problem() {
    // The patterns leave out a test that is there.
    let steps = with_tests(|commands| {
        let args = &mut named(commands, "framework_second").args;
        let at = args.iter().position(|arg| arg == "[p-su-z]*").unwrap();
        args[at] = "[p-su-vx-z]*".to_string();
    });
    let mut files = tree();
    files.insert("framework/ui/tests/wide.rs", Entry::File(Vec::new()));
    let problem = format!("{FRAMEWORK}: no part runs the integration test wide{CHANGE}");
    assert!(part_problems(&steps, &files).contains(&problem));
    // A new test, as a file or as a directory, between the patterns.
    for path in [
        "framework/ui/tests/traces.rs",
        "framework/ui/tests/traces/main.rs",
    ] {
        let mut files = tree();
        files.insert(path, Entry::File(Vec::new()));
        assert_eq!(
            one(part_problems(&check::steps(), &files)),
            format!("{FRAMEWORK}: no part runs the integration test traces{CHANGE}")
        );
    }
    // A module of a test is no test, nor are unit tests in a directory
    // `tests`, and a name for the parts to run is none that they miss.
    for path in [
        "framework/ui/src/round/tests/traces.rs",
        "framework/ui/tests/traces/other.rs",
        "framework/ui/tests/zeros.rs",
        "framework/ui/tests/3d.rs",
        "desktop/calc/tests/traces.rs",
    ] {
        let mut files = tree();
        files.insert(path, Entry::File(Vec::new()));
        assert_eq!(
            part_problems(&check::steps(), &files),
            Vec::<String>::new(),
            "{path}"
        );
    }
    // The part with the unit tests left out.
    let steps = with_tests(|commands| {
        named(commands, "framework_first")
            .args
            .retain(|arg| arg != "--lib" && arg != "--bins");
    });
    assert_eq!(
        part_problems(&steps, &tree()),
        [
            format!("{FRAMEWORK}: no part runs the unit tests of the libraries"),
            format!("{FRAMEWORK}: no part runs the unit tests of the programs"),
        ]
    );
    // One part gone, and then every part but the one that only builds.
    let steps = with_tests(|commands| commands.retain(|cmd| fact(cmd) != "framework_doc"));
    assert_eq!(
        one(part_problems(&steps, &tree())),
        format!("{FRAMEWORK}: no part runs the documentation tests")
    );
    // A part that only builds runs nothing.
    let steps = with_tests(|commands| {
        named(commands, "framework_doc")
            .args
            .push("--no-run".into());
    });
    assert_eq!(
        one(part_problems(&steps, &tree())),
        format!("{FRAMEWORK}: no part runs the documentation tests")
    );
    let steps = with_tests(|commands| {
        let gone = ["framework_first", "framework_second", "framework_doc"];
        commands.retain(|cmd| !gone.contains(&fact(cmd)));
    });
    let problems = part_problems(&steps, &tree());
    let template = format!("test template_undo{CHANGE}");
    for missed in ["libraries", "programs", "documentation tests", &template] {
        assert!(
            problems.iter().any(|problem| problem.ends_with(missed)),
            "{missed}: {problems:?}"
        );
    }
}

#[test]
fn a_test_that_two_parts_run_is_a_problem() {
    let steps = with_tests(|commands| {
        let args = &mut named(commands, "framework_second").args;
        args.extend(["--test".to_string(), "[no]*".to_string()]);
    });
    let mut files = tree();
    files.insert("framework/ui/tests/oval.rs", Entry::File(Vec::new()));
    let problems = part_problems(&steps, &files);
    let problem = format!("{FRAMEWORK}: more than one part runs the integration test oval{CHANGE}");
    assert!(problems.contains(&problem), "{problems:?}");
    let steps = with_tests(|commands| {
        named(commands, "framework_doc").args.push("--lib".into());
    });
    assert_eq!(
        one(part_problems(&steps, &tree())),
        format!("{FRAMEWORK}: more than one part runs the unit tests of the libraries")
    );
}

#[test]
fn a_test_that_requires_a_feature_is_in_no_part() {
    // Cargo refuses the command, so the check says so before it runs.
    let steps = with_tests(|commands| {
        let args = &mut named(commands, "framework_second").args;
        *args.last_mut().unwrap() = "t*".to_string();
    });
    assert_eq!(
        one(part_problems(&steps, &tree())),
        format!(
            "{FRAMEWORK}: a part runs the integration test trusted_assets, which requires a feature that the command does not turn on{CHANGE}"
        )
    );
    // A test of that name in another crate is one that the parts have to run.
    let mut files = tree();
    files.insert(
        "framework/ui/tests/trusted_assets.rs",
        Entry::File(Vec::new()),
    );
    assert_eq!(
        one(part_problems(&check::steps(), &files)),
        format!("{FRAMEWORK}: no part runs the integration test trusted_assets{CHANGE}")
    );
}

#[test]
fn patterns_are_read_as_cargo_reads_them() {
    for (pattern, name, has) in [
        ("[p-z]*", "p", true),
        ("[p-z]*", "zoom", true),
        ("[p-z]*", "oval", false),
        ("[!p-z]*", "oval", true),
        ("[!p-z]*", "zoom", false),
        ("[!p-z]*", "", false),
        ("[p-su-z]*", "undo", true),
        ("[p-su-z]*", "text", false),
        ("[abx-z]*", "b", true),
        ("[abx-z]*", "c", false),
        ("t[!r]*", "text", true),
        ("t[!r]*", "trace", false),
        ("t[!r]*", "t", false),
        ("t[!r]*", "a", false),
        ("*", "text", true),
        ("te*", "text", true),
        ("te*", "tab", false),
    ] {
        assert_eq!(pattern_has(pattern, name), Some(has), "{pattern} {name}");
    }
    for pattern in [
        "[p-z]", "text", "", "[p-z*", "p-z]*", "[]*", "[!]*", "[a-]*", "[z-a]*", "[-a]*",
        "[a-m-z]*", "[[a]*", "a?*", "a*b*",
    ] {
        assert_eq!(pattern_has(pattern, "text"), None, "{pattern}");
    }
    let steps = with_tests(|commands| {
        let args = &mut named(commands, "framework_second").args;
        *args.last_mut().unwrap() = "t?[!r]*".to_string();
    });
    let problems = part_problems(&steps, &tree());
    assert!(
        problems[0].contains("a part runs `--test t?[!r]*`; a pattern of SPLIT_TESTS"),
        "{problems:?}"
    );
}

#[test]
fn a_command_with_one_pattern_leaves_tests_out() {
    // A command that names its tests is a pass of its own; one with a pattern
    // is a part, and nothing runs the rest.
    let steps = |test: &str| {
        with_tests(|commands| {
            let mut new = named(commands, "framework_second").clone();
            new.args = [
                "test",
                "--test",
                test,
                "--manifest-path",
                "framework/Cargo.toml",
            ]
            .map(String::from)
            .to_vec();
            commands.push(new);
        })
    };
    assert_eq!(part_problems(&steps("tree"), &tree()), Vec::<String>::new());
    for pattern in ["tre?", "tre[e]", "tre*"] {
        let problems = part_problems(&steps(pattern), &tree());
        assert!(
            problems
                .iter()
                .any(|problem| problem.contains("no part runs the unit tests")),
            "{pattern}: {problems:?}"
        );
    }
}

#[test]
fn the_tests_are_not_compared_without_the_table_of_crates() {
    let mut files = tree();
    files.insert(layout::TABLE, Entry::File(Vec::new()));
    let problems = part_problems(&check::steps(), &files);
    assert!(
        problems
            .iter()
            .any(|problem| problem.starts_with(&format!("{FRAMEWORK}: {}", layout::TABLE))),
        "{problems:?}"
    );
}

/// The tracked files.
fn tree() -> Tree {
    Tree::load(&crate::repo::root()).unwrap()
}

/// The problems once the workflow has `old` replaced with `new`.
fn changed(old: &str, new: &str) -> Vec<String> {
    let mut tree = tree();
    let text = tree.text(WORKFLOW).unwrap();
    assert_eq!(text.matches(old).count(), 1, "`{old}`");
    let text = text.replace(old, new);
    tree.insert(WORKFLOW, Entry::File(text.into_bytes()));
    workflow_problems(&tree)
}

#[test]
fn the_workflow_starts_every_job() {
    assert_eq!(workflow_problems(&tree()), Vec::<String>::new());
}

#[test]
fn a_job_that_the_workflow_does_not_start_is_a_problem() {
    for name in JOBS.map(|job| job.name) {
        let started = JOBS.map(|job| job.name).join(", ");
        let left: Vec<&str> = JOBS
            .iter()
            .map(|job| job.name)
            .filter(|other| *other != name)
            .collect();
        let problem = one(changed(
            &format!("[{started}]"),
            &format!("[{}]", left.join(", ")),
        ));
        assert!(
            problem.contains(&format!("starts `{name}` 0 times")),
            "{problem}"
        );
    }
}

#[test]
fn a_job_that_the_check_does_not_have_is_a_problem() {
    let problem = one(changed(
        "framework, desktop]",
        "framework, desktop, network]",
    ));
    assert!(
        problem.contains("starts `network`, which is no part of the check"),
        "{problem}"
    );
    let problems = changed("framework, desktop]", "framwork, desktop]");
    assert_eq!(problems.len(), 2, "{problems:?}");
}

#[test]
fn the_smoke_test_runs_in_one_job() {
    // Another job than the table gives it, a name that no job has, and no
    // condition, with which every job would run it.
    let condition = "        if: ${{ matrix.job == 'display' }}\n        run: >-\n";
    for other in [
        "        if: ${{ matrix.job == 'framework' }}\n        run: >-\n",
        "        if: ${{ matrix.job == 'dispaly' }}\n        run: >-\n",
        "        run: >-\n",
    ] {
        let problem = one(changed(condition, other));
        assert!(
            problem.contains("not `${{ matrix.job == 'display' }}`"),
            "{problem}"
        );
    }
}

#[test]
fn the_smoke_test_and_the_check_run_as_they_are_listed() {
    // The smoke test commented out, with its failure hidden, only built and
    // not run, and the check of another commit.
    for (old, new, message) in [
        (
            "          CARGO_NET_OFFLINE",
            "          # CARGO_NET_OFFLINE",
            "0 steps that run",
        ),
        (
            "--ignored --nocapture",
            "--ignored --nocapture || true",
            "0 steps that run",
        ),
        (
            "--test d3_xvfb_smoke --",
            "--no-run --test d3_xvfb_smoke --",
            "0 steps that run",
        ),
        (
            "          ref: ${{ github.event.pull_request.head.sha || github.sha }}",
            "          ref: main",
            "whose `ref` is not",
        ),
        (
            "github.event.pull_request.base.sha || github.event.before",
            "github.sha",
            "whose `CHECK_BASE` is not",
        ),
        (
            "-${{ github.run_attempt }}",
            "",
            "whose `name` is not `check-receipt-",
        ),
        (
            "        if: ${{ always() }}\n        uses",
            "        uses",
            "whose `if` is missing",
        ),
    ] {
        let problem = one(changed(old, new));
        assert!(problem.contains(message), "{problem}");
    }
}

#[test]
fn a_workflow_that_is_gone_is_a_problem() {
    let empty = Tree::from_files(&[]);
    let problem = one(workflow_problems(&empty));
    assert!(
        problem.contains("nothing runs the required job"),
        "{problem}"
    );
}
