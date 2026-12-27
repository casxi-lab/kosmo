//! The replay of old inputs on the locked kalyx. A frozen corpus holds what
//! one kalyx version made of each of its inputs: the value that the text
//! reads as, whether its result reads back, and the output line. There is one
//! corpus for each version that kosmo has locked. Each input runs again, as a
//! job of the kalyx runner when kosmo submits its operation, and every output
//! line that is not the frozen one, byte for byte, must be listed in the table
//! of differences beside the corpus, with both lines and the place in the
//! contract of the locked kalyx that states the change. No entry of that
//! table excuses a text that reads as another term, condition or set, an old
//! value that no longer reads back, or a value that became another value, a
//! state or an error. A value that the locked kalyx no longer gives within the
//! limits of its request is listed like every other change.
//!
//! `data/README.md` describes the files. A corpus is never written again
//! once it is frozen, since no build holds two versions of kalyx.

mod support;

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use kalyx::command::serialize;
use kalyx::syntax::{parse_condition, parse_real_set};
use kalyx::{execute, parse};
use kosmo_jobs::{
    ErrorClass, Limits, Operand, Operation, OutcomeKind, Request, SerializeFailure, SessionId,
    Submission,
};
use kosmo_math_kalyx::{
    NotReusable, OperandRole, RequestLines, convert_from, input_start, read_back_as,
    read_output_line,
};
use kosmo_math_model::display::{Content, ValueKind};
use kosmo_math_model::version::Versions;
use kosmo_math_model::{Completeness, EditBuffer, Invalid, Rejected, Start};
use kosmo_testkit::digest::sha256_hex;
use support::jobs::KalyxJobs;
use support::{Checked, context, line, wide};

/// A frozen corpus and the table of its differences.
struct Corpus {
    /// The kalyx version that wrote it. Rows of two corpora can share a name.
    kalyx: &'static str,
    /// The file with its rows, and the SHA-256 of that file.
    text: &'static str,
    sha256: &'static str,
    /// How many rows each source has, in the order of the file.
    sources: &'static [(&'static str, usize)],
    /// The differences between the corpus and the locked kalyx.
    differences: &'static str,
}

/// The corpus frozen with kalyx 0.1.0. Its rows are those of the answer
/// vectors, of the complete inputs, of the error spans, of the random lines,
/// of the inputs near kalyx's default limits, of the names of functions and
/// constants and of the signs that kosmo did not type when the corpus was
/// frozen.
const FIRST: Corpus = Corpus {
    kalyx: "0.1.0",
    text: include_str!("data/replay-0.1.0.tsv"),
    sha256: "117d0f9b7fe16e60d49d2e5c62c85c975e3315039c100ad240d000ae7fbc7d82",
    sources: &[
        ("r02/", 58),
        ("complete/", 69),
        ("span/", 14),
        ("random/", 300),
        ("limits/", 13),
        ("names/", 20),
        ("signs/", 5),
    ],
    differences: include_str!("data/replay-0.1.0-differences.tsv"),
};

/// The corpus frozen with kalyx 0.2.0. `data/README.md` says what the rows of
/// each source are.
const SECOND: Corpus = Corpus {
    kalyx: "0.2.0",
    text: include_str!("data/replay-0.2.0.tsv"),
    sha256: "6f7e5002649e236d38dfad44ad7c2f3623a109f2a667b431c94ef54bbfdf2942",
    sources: &[
        ("kinds/", 59),
        ("operations/", 65),
        ("errors/", 50),
        ("states/", 2),
        ("functions/", 75),
        ("conditions/", 32),
        ("cancelled/", 62),
        ("names/", 16),
        ("limits/", 80),
        ("typed/", 31),
        ("random/", 130),
    ],
    differences: include_str!("data/replay-0.2.0-differences.tsv"),
};

/// Every corpus.
const CORPORA: [&Corpus; 2] = [&FIRST, &SECOND];

/// The operations that kosmo submits. The rows of the others go to kalyx
/// itself.
const SUBMITTED: [Operation; 12] = [
    Operation::Eval,
    Operation::Expand,
    Operation::Diff,
    Operation::Simplify,
    Operation::Subs,
    Operation::At,
    Operation::Roots,
    Operation::Factor,
    Operation::Fexpr,
    Operation::Ask,
    Operation::Refine,
    Operation::Ineq,
];

/// The rows whose old value the locked kalyx does not give under the default
/// limits of kosmo, with the output line that it writes instead. The larger
/// `max_work` of kosmo does not help here: scaling the sum needs integers
/// longer than `max_integer_bits`.
const LOST: [(&str, &str); 1] = [(
    "limits/07",
    "error\t0\t0\t0\tResourceLimit\t0..35\tField(max_integer_bits)\t-\t4096\tRequired(4203)\tresource limit exceeded: max_integer_bits",
)];

/// What typing the text of a row of the first corpus gives, for each row that
/// did not give a complete line while a line could hold neither comparisons
/// nor `=` nor commas. Every other row gave a complete one.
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

/// The columns of the first corpus. The last one is the output line as kalyx
/// writes it, whose own fields are separated by tabs too, without its line
/// feed.
const FIRST_COLUMNS: &str = "id\tline\toperation\tvariable\ttext\tlimits\tterm\treuse\toutput";

/// The columns of a later corpus, which also has the operands of each request
/// and what typing its text gave.
const COLUMNS: &str =
    "id\tline\toperation\tvariable\ttext\tlimits\toperands\ttyped\tterm\treuse\toutput";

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
    /// The operands beside the text, as [`operands`] reads them.
    operands: &'a str,
    /// What typing the text gave when the corpus was frozen; the first
    /// corpus does not say.
    typed: Option<&'a str>,
    /// What the kalyx version of the corpus made of them.
    reading: Reading,
}

/// What a kalyx version makes of the input of a row.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Reading {
    /// The display text of what the text reads as under wide limits, a term,
    /// a condition or a set as its operation reads it, or `-` when it reads
    /// as none. The limits of the row show in its output only.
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

/// The rows of the corpus `text`, in order.
fn rows(text: &str) -> Checked<Vec<Row<'_>>> {
    let mut lines = text.lines();
    let columns = match lines.next() {
        Some(FIRST_COLUMNS) => 9,
        Some(COLUMNS) => 11,
        header => return Err(format!("not the columns of a corpus: {header:?}").into()),
    };
    lines
        .map(|row| {
            let fields: Vec<&str> = row.splitn(columns, '\t').collect();
            let (request, operands, typed, reading) = match *fields.as_slice() {
                [a, b, c, d, e, f, term, reuse, output] if columns == 9 => {
                    ([a, b, c, d, e, f], "", None, [term, reuse, output])
                }
                [a, b, c, d, e, f, g, typed, term, reuse, output] => {
                    ([a, b, c, d, e, f], g, Some(typed), [term, reuse, output])
                }
                _ => return Err(format!("not {columns} columns: {row:?}").into()),
            };
            let [id, line, operation, variable, text, limits] = request;
            let [term, reuse, output] = reading.map(str::to_string);
            Ok(Row {
                id,
                line,
                operation,
                variable,
                text,
                limits,
                operands,
                typed,
                reading: Reading {
                    term,
                    reuse,
                    output,
                },
            })
        })
        .collect()
}

/// The operands that the column `written` holds, each with its role: entries
/// `role=text` with a `;` between them, in the order of the request. A `\`
/// or a `;` of a text has a `\` before it.
fn operands(written: &str) -> Checked<Vec<(String, String)>> {
    if written.is_empty() {
        return Ok(Vec::new());
    }
    let mut entries = Vec::new();
    let mut entry = String::new();
    let mut chars = written.chars();
    while let Some(c) = chars.next() {
        match c {
            ';' => entries.push(std::mem::take(&mut entry)),
            '\\' => match chars.next() {
                Some(c @ ('\\' | ';')) => entry.push(c),
                other => return Err(format!("a backslash before {other:?}").into()),
            },
            c => entry.push(c),
        }
    }
    entries.push(entry);
    let split = |entry: &String| {
        let (role, text) = entry.split_once('=').ok_or("role=text")?;
        Ok((role.to_string(), text.to_string()))
    };
    entries.iter().map(split).collect()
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
    output == NONE
        || (matches!(fields.next(), Some("error" | "error-at"))
            && fields.nth(3) == Some("ResourceLimit"))
}

/// The kind and the display text of the value that `output` shows, without
/// the condition and the assumptions of an answer.
fn value(output: &str) -> Option<(&str, &str)> {
    let fields: Vec<&str> = output.split('\t').collect();
    match *fields.as_slice() {
        ["value", _, _, _, text] => Some((ValueKind::Term.name(), text)),
        ["answer", _, _, _, kind, text, _, _] => Some((kind, text)),
        _ => None,
    }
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
    let old = value(&frozen.output);
    if old.is_some() && value(&now.output) != old && !limited(&now.output) {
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

/// The default limits of kalyx 0.1.0 and of kalyx 0.2.0, which a request has
/// where its row names no other. They are written out, so that each request
/// stays the same request when the default limits of kosmo or of kalyx change.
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
                "max_work" => limits.max_work = value.parse()?,
                "max_input_bytes" => limits.max_input_bytes = value.parse()?,
                "max_output_bytes" => limits.max_output_bytes = value.parse()?,
                "max_depth" => limits.max_depth = value.parse()?,
                "max_nodes" => limits.max_nodes = value.parse()?,
                "max_storage_bytes" => limits.max_storage_bytes = value.parse()?,
                "max_integer_bits" => limits.max_integer_bits = value.parse()?,
                "max_exponent" => limits.max_exponent = value.parse()?,
                "max_frames" => limits.max_frames = value.parse()?,
                _ => return Err(format!("no limit has this name: {field}").into()),
            }
        }
    }
    Ok(limits)
}

/// The operation that kosmo submits under the name `name`, if there is one.
fn submitted(name: &str) -> Option<Operation> {
    SUBMITTED
        .into_iter()
        .find(|operation| operation.name() == name)
}

/// The start symbol from which the text of an operation is read.
fn start(operation: &str) -> Start {
    match operation {
        "rel-and" | "rel-or" | "rel-not" => Start::Condition,
        "interval" | "set" | "set-complement" | "set-union" | "set-intersect"
        | "set-difference" | "contains" => Start::RealSet,
        _ => submitted(operation).map_or(Start::Input, input_start),
    }
}

/// The display text of what the locked kalyx reads from `text` where `start`
/// is read, or `-` when it reads nothing, both under wide limits.
fn term(text: &str, start: Start) -> Checked<String> {
    let mut context = context(wide());
    let display = match start {
        Start::Condition => {
            parse_condition(text, &mut context).map(|term| term.display(&mut context))
        }
        Start::RealSet => {
            parse_real_set(text, &mut context).map(|set| set.format_display(&mut context))
        }
        _ => parse(text, &mut context).map(|term| term.display(&mut context)),
    };
    display.map_or_else(|_| Ok(NONE.to_string()), |display| Ok(display?))
}

/// The display text of the value that the locked kalyx reads from `text`, a
/// value of the kind `kind`, under wide limits.
fn value_again(kind: ValueKind, text: &str) -> Checked<Option<String>> {
    // An operation that gives a value of the kind as it is. No operation
    // takes a field or an element alone: the text of an element has both.
    let plain = |operation: &str| kalyx::Request::new(operation, "", text);
    let element = |field: &str, element: &str| {
        kalyx::Request::new("field-element", "", element).with_operand("field", field)
    };
    let request = match kind {
        ValueKind::Term => return Ok(Some(term(text, Start::Input)?)),
        ValueKind::FunctionValue => plain("fexpr"),
        ValueKind::RealAlgebraic => plain("alg"),
        ValueKind::ComplexAlgebraic => plain("complex"),
        ValueKind::RealSet => plain("set"),
        ValueKind::NumberField => element(text, "a"),
        ValueKind::FieldElement => {
            let parts = text.strip_prefix("field_element(");
            let parts = parts.and_then(|parts| parts.strip_suffix(')')?.rsplit_once(", "));
            let (field, value) = parts.ok_or("a field and an element")?;
            element(field, value)
        }
        kind => return Err(format!("not read back: {kind:?}").into()),
    };
    let output = support::values::output_of(&request)?;
    let output = std::str::from_utf8(&output)?.trim_end_matches('\n');
    // A field is read as the field of an element.
    let given = match kind {
        ValueKind::NumberField => ValueKind::FieldElement,
        kind => kind,
    };
    let again = value(output).filter(|(name, _)| *name == given.name());
    let again = again.map(|(_, text)| text);
    Ok(match kind {
        ValueKind::NumberField => again
            .and_then(|text| text.strip_prefix("field_element(")?.strip_suffix(", a)"))
            .map(str::to_string),
        _ => again.map(str::to_string),
    })
}

/// Whether the value that the output line `output` shows reads back.
fn reuse(output: &str) -> Checked<&'static str> {
    let Some((name, display)) = value(output) else {
        return Ok(NONE);
    };
    let kind = ValueKind::from_name(name).ok_or("a kind that kosmo knows")?;
    let Some(start) = kind.start() else {
        return Ok(NONE);
    };
    match read_back_as(kind, display) {
        Ok(snapshot) => {
            let converted = convert_from(&snapshot, start)?;
            if value_again(kind, &converted)?.as_deref() != Some(display) {
                return Ok(ANOTHER);
            }
            Ok(SAME)
        }
        Err(NotReusable::Rejected(Rejected::InsertTooLong)) => Ok(TOO_LONG),
        Err(reason) => Err(reason.into()),
    }
}

/// The request of `row` for the job layer, which submits `operation`.
fn job_request(row: &Row, operation: Operation) -> Checked<Request> {
    let request = Request::new(operation, row.variable, row.text);
    let operands = operands(row.operands)?;
    Ok(operands.into_iter().fold(request, |request, (role, text)| {
        request.with_operand(Operand::new(role, text))
    }))
}

/// The lines of `row`, when each of them can be typed and kosmo knows the
/// role of each operand.
fn request_lines(row: &Row) -> Checked<Option<RequestLines>> {
    let roles = [
        OperandRole::Binding,
        OperandRole::Point,
        OperandRole::Property,
        OperandRole::Width,
    ];
    if row.line == NONE {
        return Ok(None);
    }
    let mut lines = RequestLines::new(line(row.line)?.snapshot());
    for (name, text) in operands(row.operands)? {
        let role = roles.into_iter().find(|role| role.name() == name);
        let (Some(role), Ok(operand)) = (role, line(&text)) else {
            return Ok(None);
        };
        lines = lines.with_operand(role, operand.snapshot());
    }
    Ok(Some(lines))
}

/// Checks that the line of `row`, when it was typed, converts to its text,
/// and that its lines give its request when each of them is complete. Returns
/// whether they gave it.
fn check_line(row: &Row) -> Checked<bool> {
    if row.line != NONE {
        let text = convert_from(&line(row.line)?.snapshot(), start(row.operation))?;
        if text != row.text {
            return Err(format!("the line converts to {text:?}").into());
        }
    }
    let (Some(operation), Some(lines)) = (submitted(row.operation), request_lines(row)?) else {
        return Ok(false);
    };
    let Ok(request) = lines.request(operation, row.variable) else {
        return Ok(false);
    };
    if request != job_request(row, operation)? {
        return Err(format!("the lines give {request:?}").into());
    }
    Ok(true)
}

/// What typing `text` one character after the other gives where `start` is
/// read: the state of the line with its holes or its invalid part, or the
/// first rejection and how many characters came before it.
fn typed(text: &str, start: Start) -> String {
    let mut buffer = EditBuffer::new();
    for (before, c) in text.chars().enumerate() {
        if let Err(rejected) = buffer.insert_char(c) {
            return format!("rejected {rejected:?} after {before}");
        }
    }
    match kosmo_math_model::parse(&buffer.snapshot().content(), start).completeness() {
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

/// The output line of the locked kalyx for `row`, whose operation kosmo does
/// not submit, written as the kalyx runner writes one: `None` for a value that
/// does not fit `limits`, and an error that does not under the default limits
/// of kalyx.
fn executed(row: &Row, limits: Limits) -> Checked<Option<Vec<u8>>> {
    let limits = kalyx::Limits::new()
        .with_max_work(limits.max_work)
        .with_max_input_bytes(limits.max_input_bytes)
        .with_max_output_bytes(limits.max_output_bytes)
        .with_max_depth(limits.max_depth)
        .with_max_nodes(limits.max_nodes)
        .with_max_storage_bytes(limits.max_storage_bytes)
        .with_max_integer_bits(limits.max_integer_bits)
        .with_max_exponent(limits.max_exponent)
        .with_max_frames(limits.max_frames);
    let mut request = kalyx::Request::new(row.operation, row.variable, row.text);
    for (role, text) in &operands(row.operands)? {
        request = request.with_operand(role, text);
    }
    let mut own = context(limits);
    let outcome = execute(&request, &mut own);
    match serialize(&outcome, &mut own) {
        Ok(written) => Ok(Some(written)),
        Err(error) if error.kind() != kalyx::ErrorKind::ResourceLimit => Err(error.into()),
        Err(_) if outcome.result().is_ok() => Ok(None),
        Err(_) => Ok(Some(serialize(
            &outcome,
            &mut context(kalyx::Limits::new()),
        )?)),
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
            term: term(row.text, start(row.operation))?,
            reuse: reuse(&row.reading.output)?.to_string(),
            output: self.output(row, limits(row.limits)?)?,
        })
    }

    /// The output of the locked kalyx for the input of `row` under `limits`.
    /// The versions are 0, as those of kalyx's own program.
    fn output(&mut self, row: &Row, limits: Limits) -> Checked<String> {
        let written = match submitted(row.operation) {
            Some(operation) => self.submit(job_request(row, operation)?, limits)?,
            None => executed(row, limits)?,
        };
        let Some(written) = written else {
            return Ok(NONE.to_string());
        };
        let output = std::str::from_utf8(&written)?
            .strip_suffix('\n')
            .ok_or("a line ends with a line feed")?;
        check_readable(row, &written, output.starts_with("error"))?;
        Ok(output.to_string())
    }

    /// The output line of a job with `request` under `limits`, or `None` when
    /// its value does not fit them.
    fn submit(&mut self, request: Request, limits: Limits) -> Checked<Option<Vec<u8>>> {
        let submission = Submission::new(self.session, Versions::default(), request);
        let submission = submission.with_limits(limits);
        let id = self.jobs.layer.submit(submission)?;
        let terminal = self.jobs.layer.wait(id).ok_or("no terminal state")?;
        match terminal.record().lines() {
            [written] => Ok(Some(written.clone())),
            [] => {
                let [report] = self.jobs.finished(id)?.requests() else {
                    return Err("not one report".into());
                };
                let ended = (report.kind(), report.error());
                let unfit = ErrorClass::Serialize(SerializeFailure::ResourceLimit);
                if ended != (OutcomeKind::Value, unfit) {
                    return Err(format!("no output line: {ended:?}").into());
                }
                Ok(None)
            }
            _ => Err("several output lines".into()),
        }
    }
}

/// Checks that kosmo reads the output line `written` for `row`. The range of
/// an error lies in a line, so an error is read only as an answer to lines
/// that kosmo submits or to a line that was typed as a value.
fn check_readable(row: &Row, written: &[u8], error: bool) -> Checked {
    let versions = Versions::default();
    let item = match (submitted(row.operation), request_lines(row)?) {
        (Some(operation), Some(lines)) => lines.read_output_line(operation, written, versions),
        _ if row.line != NONE && start(row.operation) == Start::Input => {
            read_output_line(written, versions, &line(row.line)?.snapshot())
        }
        _ if error => return Ok(()),
        _ => read_output_line(written, versions, &line("")?.snapshot()),
    };
    match item.content {
        Content::Unreadable(reason) => {
            Err(format!("kosmo cannot read the output line: {reason:?}").into())
        }
        _ => Ok(()),
    }
}

#[test]
fn each_corpus_is_the_frozen_file() -> Checked {
    for corpus in CORPORA {
        assert_eq!(sha256_hex(corpus.text.as_bytes()), corpus.sha256);
        let rows = rows(corpus.text)?;
        let mut sources: Vec<(&str, usize)> = Vec::new();
        for row in &rows {
            let source = row.id.split_inclusive('/').next().ok_or("a source")?;
            match sources.last_mut() {
                Some((last, count)) if *last == source => *count += 1,
                _ => sources.push((source, 1)),
            }
        }
        assert_eq!(sources, corpus.sources);
        // No two rows share a name.
        let names: BTreeSet<&str> = rows.iter().map(|row| row.id).collect();
        assert_eq!(names.len(), rows.len());
    }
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
    Ok(())
}

#[test]
fn the_first_corpus_holds_values_errors_and_the_reserved_names() -> Checked {
    let rows = rows(FIRST.text)?;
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

/// The kinds of values of kalyx 0.2.0. A later version can have more.
const VALUES: [&str; 23] = [
    "complex-algebraic",
    "complex-roots",
    "divrem",
    "factorization",
    "field-element",
    "function-value",
    "gcdex",
    "multivariate-division",
    "multivariate-factorization",
    "multivariate-polynomial",
    "multivariate-ring",
    "number-field",
    "partial-fractions",
    "query",
    "rational-function",
    "real-algebraic",
    "real-set",
    "relation",
    "root-count",
    "roots",
    "series",
    "squarefree",
    "term",
];

/// The kinds of errors that a request can give to kalyx 0.2.0. Its other two
/// faults, `Internal` and `VariableMismatch`, come from no request;
/// `displayed_errors.rs` and `output_lines.rs` read lines of them that are
/// written out.
const REQUESTED_ERRORS: [&str; 11] = [
    "ContradictoryAssumptions",
    "DivisionByZero",
    "InvalidBinding",
    "InvalidInterval",
    "NonIntegerExponent",
    "NotPolynomial",
    "OutsideDomain",
    "ResourceLimit",
    "Syntax",
    "UnknownSymbol",
    "Unsupported",
];

#[test]
fn the_second_corpus_holds_every_kind_of_line_value_and_error() -> Checked {
    let rows = rows(SECOND.text)?;
    let mut lines = BTreeSet::new();
    let mut values = BTreeSet::new();
    let mut errors = BTreeSet::new();
    let mut requests = BTreeSet::new();
    let mut answered = BTreeSet::new();
    let mut roles = BTreeSet::new();
    for row in &rows {
        let output = &row.reading.output;
        let mut fields = output.split('\t');
        let line = fields.next().ok_or("a field")?;
        lines.insert(line);
        if let Some((kind, _)) = value(output) {
            values.insert(kind);
            answered.insert(row.operation);
        } else if line.starts_with("error") {
            errors.insert(fields.nth(3).ok_or("a kind of error")?);
        } else if line == "state" {
            answered.insert(row.operation);
        }
        for (role, _) in operands(row.operands)? {
            roles.insert(role);
        }
        let request = (
            row.operation,
            row.variable,
            row.text,
            row.limits,
            row.operands,
        );
        assert!(requests.insert(request), "{}: twice", row.id);
    }
    // A value that does not fit the limits of its request has no line.
    let kinds = [NONE, "answer", "error", "error-at", "state", "value"];
    assert_eq!(lines, BTreeSet::from(kinds));
    assert_eq!(values, BTreeSet::from(VALUES));
    assert_eq!(errors, BTreeSet::from(REQUESTED_ERRORS));
    // Each of the 65 operations of kalyx 0.2.0 answered, and each of its 19
    // roles of an operand came up.
    assert_eq!(answered.len(), 65, "{answered:?}");
    assert_eq!(roles.len(), 19, "{roles:?}");
    Ok(())
}

#[test]
fn each_typed_line_converts_to_the_text_of_its_row() -> Checked {
    let mut found = Vec::new();
    let mut given = Vec::new();
    for corpus in CORPORA {
        let mut requests = 0;
        for row in &rows(corpus.text)? {
            match check_line(row) {
                Ok(gave) => requests += usize::from(gave),
                Err(error) => found.push(format!("{} {}: {error}", corpus.kalyx, row.id)),
            }
        }
        given.push(requests);
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
    // The lines of this many rows of each corpus gave the request. Of the rows
    // of the second one whose lines can be typed, only `errors/09` and
    // `errors/39` gave none: their operands are `x = (1` and `1 = 2`.
    assert_eq!(given, [467, 356]);
    Ok(())
}

#[test]
fn typing_each_text_gives_the_same_line_as_before_or_a_listed_one() -> Checked {
    let listed = |list: &[(&str, &'static str)], id: &str| {
        let entry = list.iter().find(|(row, _)| *row == id);
        entry.map(|(_, line)| *line)
    };
    let rows = rows(FIRST.text)?;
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
        let now = typed(row.text, start(row.operation));
        if now != expected {
            found.push(format!("{} {}: {now}, not {expected}", FIRST.kalyx, row.id));
        }
    }
    // Every later corpus says itself what typing its texts gave.
    for corpus in &CORPORA[1..] {
        for row in &self::rows(corpus.text)? {
            let before = row.typed.ok_or("what typing the text gave")?;
            let now = typed(row.text, start(row.operation));
            if now != before {
                found.push(format!("{} {}: {now}, not {before}", corpus.kalyx, row.id));
            }
        }
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
    Ok(())
}

#[test]
fn each_input_gives_the_frozen_output_or_a_listed_difference() -> Checked {
    let mut replay = Replay::new()?;
    let mut found = Vec::new();
    for corpus in CORPORA {
        let kalyx = corpus.kalyx;
        let rows = rows(corpus.text)?;
        let entries = differences(corpus.differences)?;
        for row in &rows {
            let now = match replay.reading(row) {
                Ok(now) => now,
                Err(error) => {
                    found.push(format!("{kalyx} {}: {error}", row.id));
                    continue;
                }
            };
            let entries: Vec<&Difference> =
                entries.iter().filter(|entry| entry.id == row.id).collect();
            for problem in problems(row, &now, &entries) {
                found.push(format!("{kalyx} {}: {problem}: {now:?}", row.id));
            }
        }
        for entry in &entries {
            if !rows.iter().any(|row| row.id == entry.id) {
                found.push(format!("{kalyx} {}: an entry for no row", entry.id));
            }
        }
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
    Ok(())
}

#[test]
fn the_default_limits_of_kosmo_keep_every_value_of_the_first_corpus_but_one() -> Checked {
    let mut replay = Replay::new()?;
    let mut lost = Vec::new();
    for row in &rows(FIRST.text)? {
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
fn the_first_corpus_writes_only_values_and_errors() -> Checked {
    let mut replay = Replay::new()?;
    let mut kinds = BTreeSet::new();
    for row in &rows(FIRST.text)? {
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
        operands: "",
        typed: None,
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
    for term in ["3", NONE] {
        let reread = now(&error, &|now| {
            now.term = term.to_string();
            now.output = "error\tB\t0..1".to_string();
        });
        assert_eq!(
            problems(&error, &reread, &[&entry]),
            ["the text no longer reads as the same value"]
        );
    }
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
        "state\t0\t0\t0\tNotApplicable",
    ] {
        let became = now(&value, &|now| now.output = locked.to_string());
        let locked = &escaped(locked);
        let excuse = Difference { locked, ..was };
        assert_eq!(
            problems(&value, &became, &[&excuse]),
            ["the value became something else"]
        );
    }

    let lost = now(&value, &|now| {
        now.reuse = ANOTHER.to_string();
        now.output = NONE.to_string();
    });
    let excuse = Difference {
        locked: NONE,
        ..was
    };
    assert_eq!(
        problems(&value, &lost, &[&excuse]),
        ["the old value no longer reads back in the same way"]
    );

    // The value of an answer is judged like that of a value line. Its
    // condition can change, which is a listed change.
    let row = sample("answer\t0\t0\t0\tquery\ttrue\ttrue\t-", NONE);
    for (locked, expected) in [
        ("answer\t0\t0\t0\tquery\ttrue\tx != 0\t-", None),
        (NONE, None),
        (
            "answer\t0\t0\t0\tquery\tfalse\ttrue\t-",
            Some("the value became something else"),
        ),
        (
            "answer\t0\t0\t0\tterm\ttrue\ttrue\t-",
            Some("the value became something else"),
        ),
        (
            "state\t0\t0\t0\tNotApplicable",
            Some("the value became something else"),
        ),
        (
            "error-at\t0\t0\t0\tSyntax\t-\t-\t-\t-\t-\tm\t1",
            Some("the value became something else"),
        ),
        (
            "error-at\t0\t0\t0\tResourceLimit\t-\t-\t-\t-\t-\tm\t1",
            None,
        ),
    ] {
        let became = now(&row, &|now| now.output = locked.to_string());
        let frozen = &escaped(&row.reading.output);
        let locked = &escaped(locked);
        let listed = Difference {
            frozen,
            locked,
            ..entry
        };
        let mut wrong: Vec<_> = expected.into_iter().collect();
        assert_eq!(problems(&row, &became, &[&listed]), wrong);
        wrong.push("the output changed, and no entry lists it");
        assert_eq!(problems(&row, &became, &[]), wrong);
    }

    // An output line that kosmo cannot read is found for each way to read one.
    let ways = [
        ("eval", "1+1", "1+1"),
        ("gcd", "1+1", "1+1"),
        ("set", NONE, "Icc(0, 1)"),
    ];
    for (operation, line, text) in ways {
        let row = Row {
            operation,
            line,
            text,
            ..value.clone()
        };
        check_readable(&row, b"value\t0\t0\t0\t2\n", false)?;
        for wrong in ["value\t0\t0\t0\n", "value\t0\t1\t0\t2\n"] {
            let read = check_readable(&row, wrong.as_bytes(), false);
            assert!(read.is_err(), "{operation}: {wrong:?}");
        }
    }

    // A line that converts to another text, and lines that give another
    // request, are found.
    assert!(check_line(&value)?);
    for operation in ["eval", "gcd"] {
        let mistyped = Row {
            operation,
            line: "1+2",
            ..value.clone()
        };
        assert!(check_line(&mistyped).is_err(), "{operation}");
    }
    let point = |point: &'static str| Row {
        operation: "at",
        variable: "x",
        operands: point,
        ..value.clone()
    };
    assert!(check_line(&point("point=1/2"))?);
    assert!(check_line(&point("point=1.")).is_err());
    assert!(!check_line(&point("point=1/"))?);

    // A display text that reads as another term than the one it shows.
    assert_eq!(reuse("value\t0\t0\t0\t2")?, SAME);
    assert_eq!(reuse("value\t0\t0\t0\t1+1")?, ANOTHER);

    // So it is for a value of another kind; the other kinds are not read back.
    let answer = |kind: &str, text: &str| format!("answer\t0\t0\t0\t{kind}\t{text}\t-\t-");
    for (kind, text, expected) in [
        ("real-set", "Icc(0, 1)", SAME),
        ("real-set", "union(Icc(0, 1), Icc(1, 2))", ANOTHER),
        ("real-algebraic", "root(-2 + x^2, 1)", SAME),
        ("real-algebraic", "root(-4 + x^2, 1)", ANOTHER),
        ("number-field", "field(1 + x^2, 1)", SAME),
        (
            "field-element",
            "field_element(field(1 + x^2, 1), a^2)",
            ANOTHER,
        ),
        ("query", "true; evidence: proved", NONE),
    ] {
        assert_eq!(reuse(&answer(kind, text))?, expected, "{text}");
    }

    // A `;` or a backslash in the text of an operand has a backslash before it.
    let pair = |role: &str, text: &str| (role.to_string(), text.to_string());
    assert_eq!(operands("")?, []);
    assert_eq!(
        operands("a=x = 1;b=\\;\\\\;a=")?,
        [pair("a", "x = 1"), pair("b", ";\\"), pair("a", "")]
    );
    for wrong in ["a", "a=1;", "a=\\t", "a=\\"] {
        assert!(operands(wrong).is_err(), "{wrong}");
    }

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
/// makes of it. Its line is the one of `row`, or `-` when kosmo does not
/// convert that line.
fn completed(replay: &mut Replay, row: &Row) -> Checked<String> {
    let start = start(row.operation);
    let typed_line = line(row.line).ok().map(|line| line.snapshot());
    let converts = typed_line.is_some_and(|line| convert_from(&line, start).is_ok());
    let row = Row {
        line: if converts { row.line } else { NONE },
        ..row.clone()
    };
    check_line(&row)?;
    let output = replay.output(&row, limits(row.limits)?)?;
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
        row.operands,
        &typed(row.text, start),
        &term(row.text, start)?,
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
    let mut found = Vec::new();
    for row in rows(&inputs)? {
        match completed(&mut replay, &row) {
            Ok(row) => written.push_str(&format!("{row}\n")),
            Err(error) => found.push(format!("{}: {error}", row.id)),
        }
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
    fs::write(directory.join("replay.tsv"), written)?;
    Ok(())
}
