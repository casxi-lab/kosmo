//! Repository tasks for kosmo, run from the repository root as
//! `cargo xtask <command>`.

mod assets;
mod check;
mod commits;
mod deps;
mod docs;
mod fetch;
mod golden;
mod jobs;
mod layout;
mod receipt;
mod repo;
mod trusted_assets;
mod workflows;

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

/// A command of `cargo xtask`.
struct Command {
    name: &'static str,
    about: &'static str,
}

/// Every command that `cargo xtask` provides.
const COMMANDS: &[Command] = &[
    Command {
        name: "check",
        about: "Run the layout, golden and font asset, fetch, dependency, format, Clippy, test, documentation, commit message and workflow checks; with --job <name>, run only the part that this job of CI has; with --receipt <path>, also write a JSON receipt of the run",
    },
    Command {
        name: "golden",
        about: "Write the pixel, layout tree and work-count goldens and their MANIFEST; with --verify, write them again into the build directory and compare each digest with MANIFEST",
    },
    Command {
        name: "trusted-assets",
        about: "Generate the pre-generated pure-MIT trusted-presentation .px assets and MANIFEST.toml; with --verify, regenerate into framework/target/trusted-assets and compare every byte and digest",
    },
    Command {
        name: "help",
        about: "List the commands",
    },
];

/// The environment variable that, when it is set, makes the build scripts
/// of the icu data packages of the framework's text stack compile the
/// Unicode data of the directory it names instead of their own.
const ICU4X_DATA_DIR: &str = "ICU4X_DATA_DIR";

fn print_help() {
    println!("Usage: cargo xtask <command>\n\nCommands:");
    for command in COMMANDS {
        println!("  {:<14} {}", command.name, command.about);
    }
}

/// The job and the path of the receipt that `args` give the command `check`,
/// each at most once, or `None` when they are not that command.
fn check_options<'a>(args: &[&'a str]) -> Option<(Option<&'a str>, Option<&'a str>)> {
    let ["check", options @ ..] = args else {
        return None;
    };
    let (mut job, mut receipt) = (None, None);
    for option in options.chunks(2) {
        let (given, value) = match option {
            ["--job", name] => (&mut job, name),
            ["--receipt", path] => (&mut receipt, path),
            _ => return None,
        };
        if given.replace(*value).is_some() {
            return None;
        }
    }
    Some((job, receipt))
}

/// Whether `args` is a command that builds the product workspaces: the
/// check, both forms of `golden`, and both forms of `trusted-assets`.
fn builds(args: &[&str]) -> bool {
    check_options(args).is_some()
        || matches!(
            args,
            ["golden"]
                | ["golden", "--verify"]
                | ["trusted-assets"]
                | ["trusted-assets", "--verify"]
        )
}

/// Fails, saying why, when `var`, which reads the environment, finds
/// [`ICU4X_DATA_DIR`] set to any value.
fn refuse_icu_data(var: impl Fn(&str) -> Option<OsString>) -> Result<(), String> {
    if var(ICU4X_DATA_DIR).is_none() {
        return Ok(());
    }
    Err(format!(
        "{ICU4X_DATA_DIR} is set: with it, the build scripts of the icu data packages of the framework's text stack compile the Unicode data of the directory it names, from outside the repository, instead of their own, which changes line breaking and normalization and with them the goldens; unset it and run the command again"
    ))
}

fn dispatch_with(
    args: &[&str],
    mut run_check: impl FnMut(Option<&str>, Option<PathBuf>) -> ExitCode,
    mut run_golden_update: impl FnMut() -> ExitCode,
    mut run_golden_verify: impl FnMut() -> ExitCode,
    mut run_trusted_update: impl FnMut() -> ExitCode,
    mut run_trusted_verify: impl FnMut() -> ExitCode,
    mut run_help: impl FnMut(),
) -> ExitCode {
    if let Some((job, receipt)) = check_options(args) {
        return run_check(job, receipt.map(PathBuf::from));
    }
    match args {
        ["golden"] => run_golden_update(),
        ["golden", "--verify"] => run_golden_verify(),
        ["trusted-assets"] => run_trusted_update(),
        ["trusted-assets", "--verify"] => run_trusted_verify(),
        [] | ["help"] => {
            run_help();
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("unknown command: cargo xtask {}\n", args.join(" "));
            run_help();
            ExitCode::from(2)
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    if builds(&args)
        && let Err(error) = refuse_icu_data(|name| std::env::var_os(name))
    {
        eprintln!("{error}");
        return ExitCode::FAILURE;
    }
    dispatch_with(
        &args,
        |job, receipt| check::run(repo::root(), job, receipt),
        || golden::update(&repo::root()),
        || golden::verify(&repo::root()),
        || trusted_assets::update(&repo::root()),
        || trusted_assets::verify(&repo::root()),
        print_help,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_and_golden_fail_first_when_icu_data_is_set() {
        let commands: [&[&str]; 8] = [
            &["check"],
            &["check", "--receipt", "receipt.json"],
            &["check", "--job", "display"],
            &["check", "--job", "display", "--receipt", "receipt.json"],
            &["golden"],
            &["golden", "--verify"],
            &["trusted-assets"],
            &["trusted-assets", "--verify"],
        ];
        for args in commands {
            assert!(builds(args), "{args:?}");
        }
        assert!(!builds(&[]) && !builds(&["help"]) && !builds(&["check", "--slow"]));
        assert_eq!(refuse_icu_data(|_| None), Ok(()));
        for value in ["/elsewhere/icu4x-data", ""] {
            let set = |name: &str| (name == ICU4X_DATA_DIR).then(|| OsString::from(value));
            let error = refuse_icu_data(set).unwrap_err();
            assert!(error.starts_with("ICU4X_DATA_DIR is set: "), "{error}");
        }
    }

    #[test]
    fn check_takes_a_job_and_a_receipt_each_once() {
        let options = |args: &[&str]| {
            let mut found = None;
            let code = dispatch_with(
                args,
                |job, receipt| {
                    found = Some((job.map(str::to_string), receipt));
                    ExitCode::SUCCESS
                },
                || ExitCode::FAILURE,
                || ExitCode::FAILURE,
                || ExitCode::FAILURE,
                || ExitCode::FAILURE,
                || {},
            );
            assert_eq!(code == ExitCode::SUCCESS, found.is_some(), "{args:?}");
            found
        };
        let job = || Some("display".to_string());
        let receipt = || Some(PathBuf::from("r.json"));
        assert_eq!(options(&["check"]), Some((None, None)));
        assert_eq!(options(&["check", "--job", "display"]), Some((job(), None)));
        assert_eq!(
            options(&["check", "--receipt", "r.json"]),
            Some((None, receipt()))
        );
        for args in [
            ["check", "--job", "display", "--receipt", "r.json"],
            ["check", "--receipt", "r.json", "--job", "display"],
        ] {
            assert_eq!(options(&args), Some((job(), receipt())));
        }
        for args in [
            &["check", "display"] as &[&str],
            &["check", "--job"],
            &["check", "--receipt"],
            &["check", "--job", "display", "--receipt"],
            &["check", "--job", "display", "--job", "framework"],
            &["check", "--jobs", "display"],
            &["--job", "display"],
        ] {
            assert_eq!(options(args), None, "{args:?}");
        }
    }

    #[test]
    fn golden_dispatch_routes_verify_and_update_separately() {
        let (mut check_calls, mut update_calls, mut verify_calls, mut help_calls) = (0, 0, 0, 0);
        let (mut trusted_update, mut trusted_verify) = (0, 0);
        let code = dispatch_with(
            &["golden", "--verify"],
            |_, _| {
                check_calls += 1;
                ExitCode::SUCCESS
            },
            || {
                update_calls += 1;
                ExitCode::SUCCESS
            },
            || {
                verify_calls += 1;
                ExitCode::FAILURE
            },
            || {
                trusted_update += 1;
                ExitCode::SUCCESS
            },
            || {
                trusted_verify += 1;
                ExitCode::SUCCESS
            },
            || help_calls += 1,
        );
        assert_eq!(
            (
                check_calls,
                update_calls,
                verify_calls,
                trusted_update,
                trusted_verify,
                help_calls
            ),
            (0, 0, 1, 0, 0, 0)
        );
        assert_eq!(code, ExitCode::FAILURE);

        let (mut check_calls, mut update_calls, mut verify_calls, mut help_calls) = (0, 0, 0, 0);
        let (mut trusted_update, mut trusted_verify) = (0, 0);
        let code = dispatch_with(
            &["golden"],
            |_, _| {
                check_calls += 1;
                ExitCode::SUCCESS
            },
            || {
                update_calls += 1;
                ExitCode::SUCCESS
            },
            || {
                verify_calls += 1;
                ExitCode::FAILURE
            },
            || {
                trusted_update += 1;
                ExitCode::SUCCESS
            },
            || {
                trusted_verify += 1;
                ExitCode::SUCCESS
            },
            || help_calls += 1,
        );
        assert_eq!(
            (
                check_calls,
                update_calls,
                verify_calls,
                trusted_update,
                trusted_verify,
                help_calls
            ),
            (0, 1, 0, 0, 0, 0)
        );
        assert_eq!(code, ExitCode::SUCCESS);

        let (mut trusted_update, mut trusted_verify) = (0, 0);
        let code = dispatch_with(
            &["trusted-assets"],
            |_, _| ExitCode::FAILURE,
            || ExitCode::FAILURE,
            || ExitCode::FAILURE,
            || {
                trusted_update += 1;
                ExitCode::SUCCESS
            },
            || {
                trusted_verify += 1;
                ExitCode::FAILURE
            },
            || {},
        );
        assert_eq!((trusted_update, trusted_verify), (1, 0));
        assert_eq!(code, ExitCode::SUCCESS);

        let (mut trusted_update, mut trusted_verify) = (0, 0);
        let code = dispatch_with(
            &["trusted-assets", "--verify"],
            |_, _| ExitCode::FAILURE,
            || ExitCode::FAILURE,
            || ExitCode::FAILURE,
            || {
                trusted_update += 1;
                ExitCode::SUCCESS
            },
            || {
                trusted_verify += 1;
                ExitCode::FAILURE
            },
            || {},
        );
        assert_eq!((trusted_update, trusted_verify), (0, 1));
        assert_eq!(code, ExitCode::FAILURE);
    }
}
