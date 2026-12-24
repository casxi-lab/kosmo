//! Arguments other than none, the single `--unicode`, `--version` or `calc`,
//! and `calc --display <path>` get the usage on standard error and the exit
//! code 2, with nothing on standard output.

use std::process::Command;

#[test]
fn other_arguments_get_the_usage_and_exit_with_two() {
    let cases = [
        &["-V"][..],
        &["--version", "--version"],
        &["--unicode", "--unicode"],
        &["--unicode", "calc"],
        &["--help"],
        &[""],
        &["calc", "x"],
        &["calc", "--display"],
        &["calc", "--display", ""],
        &["calc", "--display", "/run/kosmo.sock", "extra"],
    ];
    for args in cases {
        let output = Command::new(env!("CARGO_BIN_EXE_kosmo"))
            .args(args)
            .output()
            .expect("kosmo runs");
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
        assert!(output.stdout.is_empty(), "{args:?}: {output:?}");
        assert_eq!(
            output.stderr, b"Usage: kosmo [--unicode | --version | calc [--display <path>]]\n",
            "{args:?}"
        );
    }
}
