//! Call relations of a result in the terminal: a line that gives a value
//! reaches the entry that makes the pieces of a result, the one that leaves out
//! parts of a long value and the one that draws them in characters, and a line
//! that is not submitted reaches none of them.
//!
//! Because probe records are process-wide, this test owns its test binary:
//! it is the only test in this file.

// The test needs the call probes, which only the command line turns on, as
// `--features call-probes,test-hooks`; without them this file compiles empty.
#![cfg(all(feature = "test-hooks", feature = "call-probes"))]
#![forbid(unsafe_code)]

use kosmo::{Ended, job_layer, run};
use kosmo_sdk::kosmo_jobs::JobClock;
use kosmo_sdk::kosmo_math_model::presentation::Charset;
use kosmo_sdk::kosmo_scratchpad::Scratchpad;
use kosmo_sdk::kosmo_testkit::probes;

type Checked<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// The pieces of a result, what is left out of them, and their characters.
const ENTRIES: [&str; 3] = [
    "kosmo-math-model::draw",
    "kosmo-math-model::parts",
    "kosmo-math-model::shorten",
];

/// A clock that always reads 0.
struct Still;

impl JobClock for Still {
    fn now(&mut self) -> u64 {
        0
    }

    fn fork(&self) -> Box<dyn JobClock> {
        Box::new(Still)
    }
}

/// What the terminal writes for `input`.
fn run_on(input: &[u8]) -> Checked<String> {
    let mut layer = job_layer(Box::new(Still))?;
    let session = layer.open_session()?;
    let mut pad = Scratchpad::new();
    let mut input = input;
    let mut output = Vec::new();
    let ended = run(
        &mut input,
        &mut output,
        &mut pad,
        &mut layer,
        session,
        None,
        Charset::Ascii,
    );
    assert_eq!(ended, Ended::Done);
    Ok(String::from_utf8(output)?)
}

#[test]
fn a_result_reaches_its_pieces_and_its_characters() -> Checked {
    assert_eq!(run_on(b":diff\n1/\n")?.lines().count(), 2);
    let recorded = probes::recorded();
    assert!(
        ENTRIES.iter().all(|entry| !recorded.contains(entry)),
        "{recorded:?}"
    );

    assert_eq!(
        run_on(b"1/2+1/3\n")?,
        " 5\n---\n 6\nvalue (source 7, settings 0): 5/6\n"
    );
    probes::check(&ENTRIES)?;
    Ok(())
}
