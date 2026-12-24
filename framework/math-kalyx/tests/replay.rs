//! The replay of old inputs on the locked kalyx. A frozen corpus holds what
//! an earlier kalyx version made of each of its inputs: the value that the
//! text reads as, whether its result reads back, and the output line.
//! Each input runs again as a job of the kalyx runner, and every output line
//! that is not the frozen one, byte for byte, must be listed in the table of
//! differences beside the corpus, with both lines and the place in the
//! contract of the locked kalyx that states the change. No entry of that
//! table excuses a text that reads as another value, a value that became
//! another value or an error, or an old value that no longer reads back. A
//! value that the locked kalyx no longer gives within the limits of its
//! request is listed like every other change.
//!
//! `data/README.md` describes both files. A corpus is never written again
//! once it is frozen, since no build holds two versions of kalyx.

mod support;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use kalyx::parse;
use kosmo_jobs::{
    ErrorClass, Limits, Operation, OutcomeKind, Request, SerializeFailure, SessionId, Submission,
};
use kosmo_math_kalyx::{NotReusable, convert, read_back, read_output_line};
use kosmo_math_model::display::Content;
use kosmo_math_model::version::Versions;
use kosmo_math_model::{Completeness, EditBuffer, Invalid, Rejected};
use kosmo_testkit::digest::sha256_hex;
use support::jobs::KalyxJobs;
use support::{Checked, context, line, wide};

/// The corpus frozen with kalyx 0.1.0.
const CORPUS: &str = include_str!("data/replay-0.1.0.tsv");

/// The SHA-256 of the corpus.
const CORPUS_SHA256: &str = "117d0f9b7fe16e60d49d2e5c62c85c975e3315039c100ad240d000ae7fbc7d82";

/// The rows of the corpus: those of the answer vectors, of the complete
/// inputs, of the error spans, of the random lines, of the inputs near
/// kalyx's default limits, of the names of functions and constants and of the
/// signs that kosmo did not type when the corpus was frozen.
const ROWS: [(&str, usize); 7] = [
    ("r02/", 58),
    ("complete/", 69),
    ("span/", 14),
    ("random/", 300),
    ("limits/", 13),
    ("names/", 20),
    ("signs/", 5),
];

/// The rows whose old value the locked kalyx does not give under the default
/// limits of kosmo, with the output line that it writes instead. The larger
/// `max_work` of kosmo does not help here: scaling the sum needs integers
/// longer than `max_integer_bits`.
const LOST: [(&str, &str); 1] = [(
    "limits/07",
    "error\t0\t0\t0\tResourceLimit\t0..35\tField(max_integer_bits)\t-\t4096\tRequired(4203)\tresource limit exceeded: max_integer_bits",
)];

/// What typing the text of a row gives, for each row that did not give a
/// complete line while a line could hold neither comparisons nor `=` nor
/// commas. Every other row gave a complete one.
const NOT_COMPLETE: [(&str, &str); 12] = [
    ("r02/balanced_sum_2048", "rejected TooManyItems after 4096"),
    ("r02/depth_limit_1", "rejected TooDeep after 64"),
    ("r02/invalid_syntax_1", "invalid MalformedNumber@0..5"),
    ("span/12", "incomplete MissingOperand@2"),
    ("span/13", "incomplete MissingOperator@1"),
    ("span/14", "invalid SurplusRightBracket@1..2"),
    ("names/13", "incomplete MissingOperand@4"),
    ("signs/01", "rejected Character('<') after 1"),
    ("signs/02", "rejected Character('=') after 1"),
    ("signs/03", "rejected Character('!') after 1"),
    ("signs/04", "rejected Character('<') after 1"),
    ("signs/05", "rejected Character(',') after 1"),
];

/// The rows of which that changed when these signs came, with what typing
/// their text gives now.
const RETYPED: [(&str, &str); 5] = [
    ("signs/01", "invalid MisplacedCondition@1..3"),
    ("signs/02", "invalid MisplacedCondition@1..3"),
    ("signs/03", "invalid MisplacedCondition@1..3"),
    ("signs/04", "invalid MisplacedCondition@1..2"),
    ("signs/05", "invalid SurplusComma@1..2"),
];

/// The columns of a corpus. The last one is the output line as kalyx writes
/// it, whose own fields are separated by tabs too, without its line feed.
const COLUMNS: &str = "id\tline\toperation\tvariable\ttext\tlimits\tterm\treuse\toutput";

/// The differences between the corpus and the locked kalyx.
const DIFFERENCES: &str = include_str!("data/replay-0.1.0-differences.tsv");

/// The columns of a table of differences. Both output lines are written as
/// [`escaped`] gives them.
const DIFFERENCE_COLUMNS: &str = "id\tfrozen\tlocked\tcontract";

/// The mark of a column that has nothing to say.
const NONE: &str = "-";

/// The value of a row reads back: its display text gives a line whose text
/// kalyx reads as the same term.
const SAME: &str = "same";

/// The display text of the value is longer than one insertion.
const TOO_LONG: &str = "too-long";

/// The display text of the value reads as another term. No corpus holds it.
const ANOTHER: &str = "another value";

/// A row of a corpus.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Row<'a> {
    /// The source of the input and its name there.
    id: &'a str,
    /// The line as typed, or `-` when kosmo does not convert such a line and
    /// the text goes to kalyx as it is.
    line: &'a str,
    /// The operation, its variable, the text that kalyx reads and the
    /// limits, as a line of kalyx's own program holds them.
    operation: &'a str,
    variable: &'a str,
    text: &'a str,
    limits: &'a str,
    /// What the kalyx version of the corpus made of them.
    reading: Reading,
}

/// What a kalyx version makes of the input of a row.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Reading {
    /// The display text of the term that the text reads as under wide
    /// limits, or `-` when it reads as none. The limits of the row show in
    /// its output only.
    term: String,
    /// Whether the value of the corpus reads back: `same`, `too-long`, or
    /// `-` for a row without a value.
    reuse: String,
    /// The output line, without its line feed, or `-` when a value does not
    /// fit the limits of its request, so that it has no line.
    output: String,
}

/// An entry of a table of differences.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Difference<'a> {
    /// The row, by its `id`.
    id: &'a str,
    /// The output line of the corpus and that of the locked kalyx, as
    /// [`escaped`] gives them.
    frozen: &'a str,
    locked: &'a str,
    /// Where the contract of the locked kalyx states the change.
    contract: &'a str,
}

/// The rows of `corpus`, in order.
fn rows(corpus: &str) -> Checked<Vec<Row<'_>>> {
    let mut lines = corpus.lines();
    assert_eq!(lines.next(), Some(COLUMNS));
    lines
        .map(|row| {
            let columns: Vec<&str> = row.splitn(9, '\t').collect();
            let &[
                id,
                line,
                operation,
                variable,
                text,
                limits,
                term,
                reuse,
                output,
            ] = columns.as_slice()
            else {
                return Err(format!("not nine columns: {row:?}").into());
            };
            Ok(Row {
                id,
                line,
                operation,
                variable,
                text,
                limits,
                reading: Reading {
                    term: term.into(),
                    reuse: reuse.into(),
                    output: output.into(),
                },
            })
        })
        .collect()
}

/// The entries of the table of differences `table`, in order.
fn differences(table: &str) -> Checked<Vec<Difference<'_>>> {
    assert!(table.ends_with('\n') && !table.contains('\r'));
    let mut lines = table.lines();
    assert_eq!(lines.next(), Some(DIFFERENCE_COLUMNS));
    lines
        .map(|entry| {
            let columns: Vec<&str> = entry.split('\t').collect();
            let &[id, frozen, locked, contract] = columns.as_slice() else {
                return Err(format!("not four columns: {entry:?}").into());
            };
            Ok(Difference {
                id,
                frozen,
                locked,
                contract,
            })
        })
        .collect()
}

/// `output` with each backslash written `\\` and each tab `\t`, as a table of
/// differences holds it.
fn escaped(output: &str) -> String {
    output.replace('\\', "\\\\").replace('\t', "\\t")
}

/// Whether `output` says that the limits of the request ended it: it holds
/// no line, or an error of a resource limit.
fn limited(output: &str) -> bool {
    let mut fields = output.split('\t');
    output == NONE || (fields.next() == Some("error") && fields.nth(3) == Some("ResourceLimit"))
}

/// What is wrong with the reading `now` of `row` by the locked kalyx, given
/// the entries of the table of differences for that row.
fn problems(row: &Row, now: &Reading, entries: &[&Difference]) -> Vec<&'static str> {
    let frozen = &row.reading;
    let mut problems = Vec::new();
    // These three are never excused.
    if frozen.term != NONE && now.term != frozen.term {
        problems.push("the text no longer reads as the same value");
    }
    if now.reuse != frozen.reuse {
        problems.push("the old value no longer reads back in the same way");
    }
    let changed = now.output != frozen.output;
    if changed && frozen.output.starts_with("value\t") && !limited(&now.output) {
        problems.push("the value became something else");
    }
    match entries {
        [] if changed => problems.push("the output changed, and no entry lists it"),
        [] if frozen.term == NONE && now.term != NONE => {
            problems.push("the text reads as a value now, and the output did not change");
        }
        [] => {}
        [entry] => {
            if !changed {
                problems.push("an entry lists it, and the output did not change");
            }
            if entry.frozen != escaped(&frozen.output) {
                problems.push("its entry has another frozen output");
            }
            if entry.locked != escaped(&now.output) {
                problems.push("its entry has another output of the locked kalyx");
            }
            if entry.contract.trim().is_empty() || entry.contract == NONE {
                problems.push("its entry names no place in the contract");
            }
        }
        _ => problems.push("several entries list it"),
    }
    problems
}

/// The default limits of kalyx 0.1.0, under which the corpus was frozen.
/// They are written out, so that each request stays the same request when
/// the default limits of kosmo or of kalyx change.
fn frozen_limits() -> Limits {
    let mut limits = Limits::new();
    limits.max_work = 100_000;
    limits.max_input_bytes = 65_536;
    limits.max_output_bytes = 65_536;
    limits.max_depth = 128;
    limits.max_nodes = 8_192;
    limits.max_storage_bytes = 262_144;
    limits.max_integer_bits = 4_096;
    limits.max_exponent = 4_096;
    limits.max_frames = 32;
    limits
}

/// The limits of a row in the form of the `limits` column of the answer
/// vectors: those that it names, and the frozen defaults for the others.
fn limits(written: &str) -> Checked<Limits> {
    let mut limits = frozen_limits();
    if written != NONE {
        for setting in written.split(';') {
            let (field, value) = setting.split_once('=').ok_or("field=value")?;
            match field {
                "max_depth" => limits.max_depth = value.parse()?,
                "max_exponent" => limits.max_exponent = value.parse()?,
                "max_integer_bits" => limits.max_integer_bits = value.parse()?,
                _ => return Err(format!("a limit that no row sets: {field}").into()),
            }
        }
    }
    Ok(limits)
}

/// The display text of the term that the locked kalyx reads from `text`, or
/// `-` when it reads none, both under wide limits.
fn term(text: &str) -> Checked<String> {
    match parse(text, &mut context(wide())) {
        Ok(term) => Ok(term.display(&mut context(wide()))?),
        Err(_) => Ok(NONE.to_string()),
    }
}

/// Whether the value that the output line `output` shows reads back.
fn reuse(output: &str) -> Checked<&'static str> {
    let Some(display) = output.strip_prefix("value\t0\t0\t0\t") else {
        return Ok(NONE);
    };
    match read_back(display) {
        Ok(snapshot) => {
            let converted = convert(&snapshot)?;
            if term(&converted)? != display {
                return Ok(ANOTHER);
            }
            Ok(SAME)
        }
        Err(NotReusable::Rejected(Rejected::InsertTooLong)) => Ok(TOO_LONG),
        Err(reason) => Err(reason.into()),
    }
}

/// Checks that the line of `row`, when it was typed, converts to its text.
fn check_line(row: &Row) -> Checked {
    if row.line != NONE {
        let text = convert(&line(row.line)?.snapshot())?;
        if text != row.text {
            return Err(format!("the line converts to {text:?}").into());
        }
    }
    Ok(())
}

/// What typing `text` one character after the other gives: the state of the
/// line with its holes or its invalid part, or the first rejection and how
/// many characters came before it.
fn typed(text: &str) -> String {
    let mut buffer = EditBuffer::new();
    for (before, c) in text.chars().enumerate() {
        if let Err(rejected) = buffer.insert_char(c) {
            return format!("rejected {rejected:?} after {before}");
        }
    }
    match buffer.completeness() {
        Completeness::Complete => "complete".to_string(),
        Completeness::Incomplete(holes) => {
            let holes = holes
                .iter()
                .map(|hole| format!(" {:?}@{}", hole.kind, hole.position.index));
            format!("incomplete{}", holes.collect::<String>())
        }
        Completeness::Invalid(Invalid { kind, fragment }) => {
            format!("invalid {kind:?}@{}..{}", fragment.start(), fragment.end())
        }
    }
}

/// The job layer on which the rows run, with its session.
struct Replay {
    jobs: KalyxJobs,
    session: SessionId,
}

impl Replay {
    fn new() -> Checked<Replay> {
        let mut jobs = KalyxJobs::new()?;
        let session = jobs.layer.open_session()?;
        Ok(Replay { jobs, session })
    }

    /// What the locked kalyx makes of the input of `row`, and whether the
    /// old value of `row` still reads back.
    fn reading(&mut self, row: &Row) -> Checked<Reading> {
        Ok(Reading {
            term: term(row.text)?,
            reuse: reuse(&row.reading.output)?.to_string(),
            output: self.output(row, limits(row.limits)?)?,
        })
    }

    /// The output of the locked kalyx for the input of `row` under `limits`.
    /// When the line was typed, kosmo reads the output line as an answer to
    /// it. The versions are 0, as those of kalyx's own program.
    fn output(&mut self, row: &Row, limits: Limits) -> Checked<String> {
        let operation = [Operation::Eval, Operation::Expand, Operation::Diff]
            .into_iter()
            .find(|operation| operation.name() == row.operation)
            .ok_or("an operation that kosmo submits")?;
        let request = Request::new(operation, row.variable, row.text);
        let submission = Submission::new(self.session, Versions::default(), request);
        let submission = submission.with_limits(limits);
        let id = self.jobs.layer.submit(submission)?;
        let terminal = self.jobs.layer.wait(id).ok_or("no terminal state")?;
        let written = match terminal.record().lines() {
            [written] => written,
            [] => {
                let [report] = self.jobs.finished(id)?.requests() else {
                    return Err("not one report".into());
                };
                let ended = (report.kind(), report.error());
                let unfit = ErrorClass::Serialize(SerializeFailure::ResourceLimit);
                if ended != (OutcomeKind::Value, unfit) {
                    return Err(format!("no output line: {ended:?}").into());
                }
                return Ok(NONE.to_string());
            }
            _ => return Err("several output lines".into()),
        };
        if row.line != NONE {
            let snapshot = line(row.line)?.snapshot();
            let item = read_output_line(written, Versions::default(), &snapshot);
            if let Content::Unreadable(reason) = item.content {
                return Err(format!("kosmo cannot read the output line: {reason:?}").into());
            }
        }
        let output = std::str::from_utf8(written)?
            .strip_suffix('\n')
            .ok_or("a line ends with a line feed")?;
        Ok(output.to_string())
    }
}

#[test]
fn the_corpus_is_the_frozen_file() -> Checked {
    assert_eq!(sha256_hex(CORPUS.as_bytes()), CORPUS_SHA256);
    let rows = rows(CORPUS)?;
    let mut counts = BTreeMap::new();
    for row in &rows {
        let source = row.id.split_inclusive('/').next().ok_or("a source")?;
        *counts.entry(source).or_insert(0) += 1;
    }
    assert_eq!(counts, BTreeMap::from(ROWS));
    // The limits written out are the default limits of the locked kalyx too;
    // those of kosmo may differ. When a kalyx version has other defaults,
    // this comparison goes, and the limits written out stay.
    let ours = frozen_limits();
    let theirs = kalyx::Limits::new();
    assert_eq!(ours.max_work, theirs.max_work);
    assert_eq!(ours.max_input_bytes, theirs.max_input_bytes);
    assert_eq!(ours.max_output_bytes, theirs.max_output_bytes);
    assert_eq!(ours.max_depth, theirs.max_depth);
    assert_eq!(ours.max_nodes, theirs.max_nodes);
    assert_eq!(ours.max_storage_bytes, theirs.max_storage_bytes);
    assert_eq!(ours.max_integer_bits, theirs.max_integer_bits);
    assert_eq!(ours.max_exponent, theirs.max_exponent);
    assert_eq!(ours.max_frames, theirs.max_frames);
    // No two rows share a name.
    let names: BTreeMap<&str, &Row> = rows.iter().map(|row| (row.id, row)).collect();
    assert_eq!(names.len(), rows.len());
    // Both kinds of output lines that kalyx 0.1.0 writes for the operations
    // that kosmo submits are there, and no other.
    for kind in ["value\t", "error\t"] {
        assert!(rows.iter().any(|row| row.reading.output.starts_with(kind)));
    }
    for row in &rows {
        let output = &row.reading.output;
        assert!(output.starts_with("value\t") || output.starts_with("error\t"));
    }
    // So is each reserved name.
    for name in ["pi", "i", "undefined"] {
        let holds = |row: &&Row| {
            row.text
                .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                .any(|word| word == name)
        };
        assert!(rows.iter().any(|row| holds(&row)), "{name}");
    }
    Ok(())
}

#[test]
fn each_typed_line_converts_to_the_text_of_its_row() -> Checked {
    let mut found = Vec::new();
    for row in &rows(CORPUS)? {
        if let Err(error) = check_line(row) {
            found.push(format!("{}: {error}", row.id));
        }
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
    Ok(())
}

#[test]
fn typing_each_text_gives_the_same_line_as_before_or_a_listed_one() -> Checked {
    let listed = |list: &[(&str, &'static str)], id: &str| {
        let entry = list.iter().find(|(row, _)| *row == id);
        entry.map(|(_, line)| *line)
    };
    let rows = rows(CORPUS)?;
    for (id, now) in RETYPED {
        assert_ne!(listed(&NOT_COMPLETE, id), Some(now), "{id}");
    }
    for (id, _) in RETYPED.iter().chain(&NOT_COMPLETE) {
        assert!(rows.iter().any(|row| row.id == *id), "{id}");
    }
    let mut found = Vec::new();
    for row in &rows {
        let before = listed(&NOT_COMPLETE, row.id).unwrap_or("complete");
        let expected = listed(&RETYPED, row.id).unwrap_or(before);
        let now = typed(row.text);
        if now != expected {
            found.push(format!("{}: {now}, not {expected}", row.id));
        }
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
    Ok(())
}

#[test]
fn each_input_gives_the_frozen_output_or_a_listed_difference() -> Checked {
    let rows = rows(CORPUS)?;
    let entries = differences(DIFFERENCES)?;
    let mut replay = Replay::new()?;
    let mut found = Vec::new();
    for row in &rows {
        let now = match replay.reading(row) {
            Ok(now) => now,
            Err(error) => {
                found.push(format!("{}: {error}", row.id));
                continue;
            }
        };
        let entries: Vec<&Difference> = entries.iter().filter(|entry| entry.id == row.id).collect();
        for problem in problems(row, &now, &entries) {
            found.push(format!("{}: {problem}: {now:?}", row.id));
        }
    }
    for entry in &entries {
        if !rows.iter().any(|row| row.id == entry.id) {
            found.push(format!("{}: an entry for no row", entry.id));
        }
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
    Ok(())
}

#[test]
fn the_default_limits_of_kosmo_keep_every_old_value_but_one() -> Checked {
    let mut replay = Replay::new()?;
    let mut lost = Vec::new();
    for row in &rows(CORPUS)? {
        if !row.reading.output.starts_with("value\t") {
            continue;
        }
        let output = replay
            .output(row, Limits::new())
            .map_err(|error| format!("{}: {error}", row.id))?;
        if output != row.reading.output {
            lost.push((row.id, output));
        }
    }
    assert_eq!(lost, LOST.map(|(id, output)| (id, output.to_string())));
    Ok(())
}

#[test]
fn the_operations_of_kosmo_write_only_values_and_errors() -> Checked {
    let mut replay = Replay::new()?;
    let mut kinds = BTreeSet::new();
    for row in &rows(CORPUS)? {
        let output = replay
            .output(row, limits(row.limits)?)
            .map_err(|error| format!("{}: {error}", row.id))?;
        kinds.extend(output.split('\t').next().map(str::to_string));
    }
    // A value that does not fit the limits of its request has no line.
    assert_eq!(
        kinds,
        BTreeSet::from([NONE, "error", "value"].map(str::to_string))
    );
    Ok(())
}

/// A row whose text reads as a term, with the output line `output`.
fn sample(output: &str, reuse: &str) -> Row<'static> {
    Row {
        id: "sample/1",
        line: "1+1",
        operation: "eval",
        variable: "",
        text: "1+1",
        limits: NONE,
        reading: Reading {
            term: "2".to_string(),
            reuse: reuse.to_string(),
            output: output.to_string(),
        },
    }
}

#[test]
fn the_comparison_finds_each_kind_of_problem() -> Checked {
    let value = sample("value\t0\t0\t0\t2", SAME);
    let error = sample("error\tA\t0..1", NONE);
    let entry = Difference {
        id: "sample/1",
        frozen: "error\\tA\\t0..1",
        locked: "error\\tB\\t0..1",
        contract: "a section",
    };
    let now = |row: &Row, change: &dyn Fn(&mut Reading)| {
        let mut now = row.reading.clone();
        change(&mut now);
        now
    };
    let same = |row: &Row| now(row, &|_| ());
    let other = now(&error, &|now| now.output = "error\tB\t0..1".to_string());

    // An unchanged row without an entry, and a changed one with its entry.
    assert_eq!(problems(&value, &same(&value), &[]), [""; 0]);
    assert_eq!(problems(&error, &same(&error), &[]), [""; 0]);
    assert_eq!(problems(&error, &other, &[&entry]), [""; 0]);

    // Changes that no entry excuses.
    let another = now(&value, &|now| now.term = "3".to_string());
    assert_eq!(
        problems(&value, &another, &[]),
        ["the text no longer reads as the same value"]
    );
    let unread = now(&error, &|now| {
        now.term = NONE.to_string();
        now.output = "error\tB\t0..1".to_string();
    });
    assert_eq!(
        problems(&error, &unread, &[&entry]),
        ["the text no longer reads as the same value"]
    );
    let kept = now(&value, &|now| now.reuse = TOO_LONG.to_string());
    assert_eq!(
        problems(&value, &kept, &[]),
        ["the old value no longer reads back in the same way"]
    );
    let was = Difference {
        frozen: "value\\t0\\t0\\t0\\t2",
        ..entry
    };
    for locked in [
        "value\t0\t0\t0\t3",
        "value\t0\t0\t0\tResourceLimit",
        "error\t0\t0\t0\tSyntax\t0..1",
    ] {
        let became = now(&value, &|now| now.output = locked.to_string());
        let locked = &escaped(locked);
        let excuse = Difference { locked, ..was };
        assert_eq!(
            problems(&value, &became, &[&excuse]),
            ["the value became something else"]
        );
    }

    // A display text that reads as another term than the one it shows.
    assert_eq!(reuse("value\t0\t0\t0\t2")?, SAME);
    assert_eq!(reuse("value\t0\t0\t0\t1+1")?, ANOTHER);

    // A backslash before a `t` is not a tab in a table of differences.
    assert_eq!(escaped("a\\tb\tc"), "a\\\\tb\\tc");

    // A value that the limits of its request end now is a listed change.
    for locked in [NONE, "error\t0\t0\t0\tResourceLimit\t0..1"] {
        let lost = now(&value, &|now| now.output = locked.to_string());
        let locked = &escaped(locked);
        let listed = Difference { locked, ..was };
        assert_eq!(problems(&value, &lost, &[&listed]), [""; 0]);
        assert_eq!(
            problems(&value, &lost, &[]),
            ["the output changed, and no entry lists it"]
        );
    }

    // A change without an entry, and entries that do not fit the change.
    assert_eq!(
        problems(&error, &other, &[]),
        ["the output changed, and no entry lists it"]
    );
    let mut unread_before = error.clone();
    unread_before.reading.term = NONE.to_string();
    assert_eq!(
        problems(&unread_before, &same(&error), &[]),
        ["the text reads as a value now, and the output did not change"]
    );
    let needless = Difference {
        locked: entry.frozen,
        ..entry
    };
    assert_eq!(
        problems(&error, &same(&error), &[&needless]),
        ["an entry lists it, and the output did not change"]
    );
    let old = Difference {
        frozen: "error\\tC",
        ..entry
    };
    assert_eq!(
        problems(&error, &other, &[&old]),
        ["its entry has another frozen output"]
    );
    let new = Difference {
        locked: "error\\tC",
        ..entry
    };
    assert_eq!(
        problems(&error, &other, &[&new]),
        ["its entry has another output of the locked kalyx"]
    );
    for contract in ["", " ", NONE] {
        let unnamed = Difference { contract, ..entry };
        assert_eq!(
            problems(&error, &other, &[&unnamed]),
            ["its entry names no place in the contract"]
        );
    }
    assert_eq!(
        problems(&error, &other, &[&entry, &entry]),
        ["several entries list it"]
    );
    Ok(())
}

/// The row of a corpus for the input of `row`, with what the locked kalyx
/// makes of it.
fn completed(replay: &mut Replay, row: &Row) -> Checked<String> {
    check_line(row)?;
    let output = replay.output(row, limits(row.limits)?)?;
    let reuse = reuse(&output)?;
    if reuse == ANOTHER {
        return Err("the value reads back as another one".into());
    }
    let columns = [
        row.id,
        row.line,
        row.operation,
        row.variable,
        row.text,
        row.limits,
        &term(row.text)?,
        reuse,
        &output,
    ];
    Ok(columns.join("\t"))
}

#[test]
#[ignore = "writes a corpus for the locked kalyx; data/README.md says how to run it"]
fn write_corpus() -> Checked {
    let directory = Path::new(env!("CARGO_TARGET_TMPDIR"));
    let inputs = directory.join("replay-inputs.tsv");
    let inputs =
        fs::read_to_string(&inputs).map_err(|error| format!("{}: {error}", inputs.display()))?;
    let mut replay = Replay::new()?;
    let mut written = format!("{COLUMNS}\n");
    for row in rows(&inputs)? {
        let row = completed(&mut replay, &row).map_err(|error| format!("{}: {error}", row.id))?;
        written.push_str(&row);
        written.push('\n');
    }
    fs::write(directory.join("replay.tsv"), written)?;
    Ok(())
}
