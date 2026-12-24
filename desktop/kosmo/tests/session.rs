//! Checked-in sessions. The script in `tests/data/session-input.txt` goes to
//! the standard input of the built `kosmo` through a pipe, and its standard
//! output is `tests/data/session-output.txt`, byte for byte, in two runs. The
//! script in `tests/data/formulas-input.txt` shows results in two dimensions,
//! with the output that is expected for each character set.

use std::io::Write;
use std::process::{Command, Output, Stdio};

use kosmo::{Ended, job_layer, run};
use kosmo_sdk::kosmo_jobs::stub::HostStub;
use kosmo_sdk::kosmo_jobs::{
    ErrorClass, Finished, JobBackend, JobClock, JobId, JobLayer, JobRequest, Operation,
    OutcomeKind, Report, RequestReport, Submission,
};
use kosmo_sdk::kosmo_math_kalyx::{KalyxPreparer, KalyxRunner};
use kosmo_sdk::kosmo_math_model::presentation::Charset;
use kosmo_sdk::kosmo_scratchpad::Scratchpad;

type Checked<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// The script: two derivatives, an incomplete line, a line that is not in
/// the syntax and the history.
const SCRIPT: &[u8] = include_bytes!("data/session-input.txt");

/// What `kosmo` writes for it.
const EXPECTED: &[u8] = include_bytes!("data/session-output.txt");

/// The script of the formulas: a fraction, a root, a function by cases, a
/// function with a condition, an inequality, a question, roots in smaller
/// intervals, a state and an error, and the history.
const FORMULAS: &[u8] = include_bytes!("data/formulas-input.txt");

/// What the terminal writes for it with each character set.
const DRAWN: [(Charset, &str); 2] = [
    (
        Charset::Ascii,
        include_str!("data/formulas-output-ascii.txt"),
    ),
    (
        Charset::Unicode,
        include_str!("data/formulas-output-unicode.txt"),
    ),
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

/// The host stub with the kalyx runner, but for `:factor`. kalyx says that it
/// cannot factor the polynomial of the script only after more work than a job
/// of kosmo has, so another job layer computes that request with ten times the
/// work and this backend reports what it gave.
struct MoreWork {
    jobs: HostStub<KalyxPreparer>,
    finished: Option<Report>,
}

impl JobBackend for MoreWork {
    fn submit(&mut self, request: JobRequest) {
        if request.requests()[0].operation() == Operation::Factor {
            self.finished = with_more_work(&request);
        } else {
            self.jobs.submit(request);
        }
    }

    fn cancel(&mut self, id: JobId) {
        self.jobs.cancel(id);
    }

    fn try_report(&mut self) -> Option<Report> {
        self.finished.take().or_else(|| self.jobs.try_report())
    }

    fn wait_report(&mut self) -> Option<Report> {
        self.finished.take().or_else(|| self.jobs.wait_report())
    }

    fn shutdown(&mut self) {
        self.jobs.shutdown();
    }
}

/// The report of `request`, computed with ten times the work.
fn with_more_work(request: &JobRequest) -> Option<Report> {
    let mut layer = job_layer(Box::new(Still)).ok()?;
    let session = layer.open_session().ok()?;
    let mut limits = request.limits();
    limits.max_work *= 10;
    let again = Submission::several(session, request.versions(), request.requests().to_vec())?;
    let id = layer.submit(again.with_limits(limits)).ok()?;
    let line = layer.wait(id)?.into_record().into_lines().pop();
    let report = RequestReport::new(
        OutcomeKind::State,
        ErrorClass::NoError,
        line,
        request.versions().into(),
    );
    Some(Report::Finished(Finished::new(
        request.id(),
        vec![report],
        None,
    )))
}

/// What the terminal writes for the formulas with `charset`.
fn formulas(charset: Charset) -> Checked<Vec<u8>> {
    let backend = MoreWork {
        jobs: HostStub::new(KalyxPreparer::new(), KalyxRunner::new(Box::new(Still)))?,
        finished: None,
    };
    let mut layer = JobLayer::new(backend, Box::new(Still));
    let session = layer.open_session()?;
    let mut pad = Scratchpad::new();
    let mut input = FORMULAS;
    let mut output = Vec::new();
    let ended = run(
        &mut input,
        &mut output,
        &mut pad,
        &mut layer,
        session,
        None,
        charset,
    );
    assert_eq!(ended, Ended::Done);
    assert_eq!(layer.backend().jobs.live_threads(), 0);
    Ok(output)
}

/// One run of `kosmo` with `args` on the script, with `locale` in the
/// variables that name one.
fn session(args: &[&str], locale: &str) -> Checked<Output> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_kosmo"))
        .args(args)
        .env("LANG", locale)
        .env("LC_ALL", locale)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    // The output is far smaller than a pipe holds, so the script is written
    // whole before the output is read; dropping the pipe ends the input.
    child
        .stdin
        .take()
        .ok_or("no standard input")?
        .write_all(SCRIPT)?;
    Ok(child.wait_with_output()?)
}

/// Asserts that `run` ended with 0 and wrote only `expected`.
fn assert_wrote(run: &Output, expected: &[u8]) {
    assert_eq!(run.status.code(), Some(0), "{run:?}");
    assert!(run.stderr.is_empty(), "{run:?}");
    assert_eq!(
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(expected)
    );
    assert_eq!(run.stdout, expected);
}

#[test]
fn the_session_writes_the_expected_output_in_two_runs() {
    let first = session(&[], "C").unwrap();
    let second = session(&[], "C").unwrap();
    for run in [&first, &second] {
        assert_wrote(run, EXPECTED);
    }
    assert_eq!(first.stdout, second.stdout);
}

#[test]
fn only_the_argument_chooses_the_characters_of_the_formulas() {
    // One formula of the session has a sign that the sets draw differently.
    let ascii = String::from_utf8_lossy(EXPECTED);
    let unicode = ascii.replace("\n3*x\n", "\n3\u{22c5}x\n");
    assert_ne!(ascii, unicode);
    for locale in ["C", "en_US.UTF-8"] {
        assert_wrote(&session(&[], locale).unwrap(), EXPECTED);
        assert_wrote(
            &session(&["--unicode"], locale).unwrap(),
            unicode.as_bytes(),
        );
    }
}

#[test]
fn a_session_draws_its_formulas_as_expected_with_both_character_sets() {
    for (charset, expected) in DRAWN {
        for _ in 0..2 {
            let output = formulas(charset).unwrap();
            assert_eq!(String::from_utf8_lossy(&output), expected);
            assert_eq!(output, expected.as_bytes());
        }
    }
}

#[test]
fn a_session_writes_no_character_that_acts_on_the_terminal() {
    for (charset, expected) in DRAWN {
        let mut others: Vec<char> = expected
            .chars()
            .filter(|c| !(' '..='~').contains(c) && *c != '\n')
            .collect();
        others.sort_unstable();
        others.dedup();
        // With the signs of notation there are those of its formulas: minus,
        // not equal, the lines of fractions and roots and a brace.
        let signs = match charset {
            Charset::Ascii => "",
            Charset::Unicode => "\u{2212}\u{221a}\u{2260}\u{23a7}\u{23a8}\u{23a9}\u{2500}\u{250c}",
        };
        assert_eq!(others, signs.chars().collect::<Vec<char>>());
        assert!(expected.lines().all(|line| !line.ends_with(' ')));
    }
    // The lines of the results are the same with both.
    let lines = |text: &'static str| -> Vec<&'static str> {
        text.lines()
            .filter(|line| line.contains("source "))
            .collect()
    };
    assert_eq!(lines(DRAWN[0].1), lines(DRAWN[1].1));
}
