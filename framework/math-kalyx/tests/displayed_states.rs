//! States: a state line shows the name of its state. Of the operations that
//! kosmo submits, only `factor` ends in a state in kalyx 0.2.0, and the input
//! found for it needs more work than kosmo's default limits allow. The states
//! that no operation gives have the line that kalyx 0.2.0's own tests assert
//! for `IterationLimit` under the versions 1, 2 and 3.

mod support;

use kosmo_jobs::{Limits, Operation, OutcomeKind, Request, Submission, TerminalState};
use kosmo_math_kalyx::read_output_line;
use kosmo_math_model::display::{Content, Freshness};
use kosmo_math_model::version::{ContextVersion, SettingsVersion, Versions};
use support::jobs::{KalyxJobs, typed};
use support::{Checked, line};

/// A polynomial of degree 5 in `x` that is irreducible, which none of the 512
/// primes that kalyx 0.2.0 tries can show: `c*x^5 - d`, with those of the
/// primes that leave the remainder 1 when divided by 5 shared out between the
/// factors of `c` and those of `d`.
const NOT_FACTORED: &str = "6811075611867082201360031676232673440072885424682655032904744748485079\
                             9943453323328527248341381433831000251796734346774955793184058939311832\
                             989177278524394598549858721045476501475499001922818501*x^5-27566768188\
                             4241778058964623927336912645409819822639805343471072818918848151725318\
                             6653877843103974739387275482790434652162679341670097805475394619536035\
                             7249816920386286469847825434559335937012551";

#[test]
fn a_state_line_shows_the_name_of_its_state() -> Checked {
    // A line typed as one insertion has the source version 1.
    let snapshot = line("1+2")?.snapshot();
    let versions = Versions {
        source: snapshot.version(),
        context: ContextVersion::new(2),
        settings: SettingsVersion::new(3),
    };
    assert_eq!(versions.source.get(), 1);
    let item = read_output_line(b"state\t1\t2\t3\tIterationLimit\n", versions, &snapshot);
    assert_eq!(item.content, Content::State("IterationLimit".to_string()));
    assert_eq!(
        item.render(Freshness::Current),
        "state (source 1, settings 3): IterationLimit"
    );
    Ok(())
}

#[test]
fn a_polynomial_that_kalyx_cannot_factor_shows_a_state() -> Checked {
    let mut jobs = KalyxJobs::new()?;
    let session = jobs.layer.open_session()?;
    let line = typed(NOT_FACTORED)?;
    let factor = Request::new(Operation::Factor, "x", line.text.as_str());
    let shown = |limits: Limits, jobs: &mut KalyxJobs| -> Checked<(OutcomeKind, String)> {
        let submission =
            Submission::new(session, line.versions, factor.clone()).with_limits(limits);
        let id = jobs.layer.submit(submission)?;
        let terminal = jobs.layer.wait(id).ok_or("no terminal state")?;
        let [bytes] = terminal.record().lines() else {
            return Err("not one line".into());
        };
        let item = read_output_line(bytes, line.versions, &line.snapshot);
        let [report] = jobs.finished(id)?.requests() else {
            return Err("not one request report".into());
        };
        if report.kind() == OutcomeKind::State {
            assert_eq!(terminal.record().state(), TerminalState::Completed);
            assert_eq!(item.content, Content::State("NotApplicable".to_string()));
        }
        Ok((report.kind(), item.render(Freshness::Current)))
    };

    let mut limits = Limits::new();
    limits.max_work = 10_000_000;
    assert_eq!(
        shown(limits, &mut jobs)?,
        (
            OutcomeKind::State,
            "state (source 1, settings 0): NotApplicable".to_string()
        )
    );
    // Under kosmo's default limits the work stops first.
    let (kind, text) = shown(Limits::new(), &mut jobs)?;
    assert_eq!(kind, OutcomeKind::ResourceLimit);
    assert!(
        text.starts_with("error (source 1, settings 0): ResourceLimit"),
        "{text}"
    );
    Ok(())
}
