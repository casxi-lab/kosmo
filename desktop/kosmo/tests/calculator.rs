//! `kosmo calc` runs the one-line calculator on the headless backend until
//! it is idle and writes its view model record, the expected record in
//! `tests/data/calc-output.txt`, byte for byte, with the exit code 0.

use std::process::Command;

/// The record of a calculator with an empty line, no result and no
/// history.
const EXPECTED: &[u8] = include_bytes!("data/calc-output.txt");

#[test]
fn the_calculator_writes_its_view_model_record_and_exits_with_zero() {
    let output = Command::new(env!("CARGO_BIN_EXE_kosmo"))
        .arg("calc")
        .output()
        .expect("kosmo runs");
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(EXPECTED)
    );
    assert_eq!(output.stdout, EXPECTED);
}
