//! The workflows step: the GitHub Actions workflows keep to a safe form.
//!
//! # Interface
//!
//! This module uses only the standard library and `yaml-rust2`, so that it
//! can be copied unchanged into the xtask of another repository. The caller
//! gives [`check`] every entry that Git tracks, as a repository-relative path
//! with `/` separators together with the content of a regular file, or `None`
//! for a symbolic link or a submodule, and fails the step when the returned
//! list of problems is not empty. [`is_workflow`] tells which paths the step
//! reads, for a caller that reports them.
//!
//! # Files
//!
//! A workflow file is a tracked regular file below [`DIR`], in any
//! subdirectory, whose name ends in `.yml` or `.yaml` in any letter case.
//! A tracked entry at or below [`DIR`] that is not a regular file, such as a
//! symbolic link or a submodule, is rejected, and so is a workflow file whose
//! content is not UTF-8.
//!
//! # Parser policy
//!
//! One byte order mark at the start of a file is skipped. Before parsing, a
//! file is rejected if it holds, anywhere and in comments too, a character
//! that YAML parsers do not read alike: a control character other than tab,
//! line feed and carriage return, the separators U+2028 and U+2029, a byte
//! order mark after the start, or U+FFFE or U+FFFF. For example, `yaml-rust2`
//! ends the input at U+0000, and U+0085, U+2028 and U+2029 end a line in
//! YAML 1.1 only.
//!
//! A workflow file holds exactly one YAML document whose root is a mapping.
//! Anchors, aliases, the merge key `<<`, keys that are not scalars and keys
//! that occur twice in one mapping are rejected, so that the structure the
//! rules see is the structure GitHub runs.
//!
//! # Rules
//!
//! 1. Neither the text of a workflow file nor any key or scalar that the
//!    parser decodes from it contains `pull_request_target` in any letter
//!    case, so a comment and an escape such as `"pull_request_\x74arget"`
//!    count as well.
//! 2. Every job below `jobs` has a `permissions` key of its own; the
//!    workflow-level `permissions` does not count.
//! 3. In a workflow whose `on` triggers include `pull_request` in any letter
//!    case, or a trigger that rule 1 rejects, no job's `permissions` requests
//!    write access: each is `read-all`, `{}` or a mapping of permissions to
//!    `read` or `none`, so that `write-all`, a `write` grant and any other
//!    value are rejected. Nothing outside `on` references the `secrets`
//!    context: no `${{ }}` expression and no `if` condition names it, and no
//!    key is `secrets`, all in any letter case. This covers
//!    `secrets.GITHUB_TOKEN` as well. The rule fails closed: a string literal
//!    `'secrets'` in an expression and a key named `secrets`, such as an
//!    environment variable or an action input, count as references too. A
//!    workflow whose `on` is missing, empty or cannot be read is reported and
//!    checked as one that runs on `pull_request`. An `on` is empty when it
//!    is a YAML null, such as no value or `~`, an empty list or an empty
//!    mapping, or when one of its events is a YAML null.
//!
//! # A check that is split into jobs
//!
//! [`check_split`] is for a repository whose branch rules require one job
//! that gathers the results of the jobs that run the parts of its check.
//! GitHub lets a pull request merge when the required job is skipped, as a
//! job is by default when one that it needs has failed, and it gives
//! `success` as the result of a job with `continue-on-error` that failed. So
//! the workflow that a [`Split`] describes is held to one form, and anything
//! else in it is a problem:
//!
//! 1. The workflow has the keys `name`, `on` and `jobs` only, and two jobs:
//!    the one that runs the parts, and the required one. No job of another
//!    workflow has the name of the required one, or a name with an expression,
//!    which could give it.
//! 2. The required job needs every other job of the workflow, has
//!    `if: ${{ always() }}`, and has one step, which runs [`GATHER`] on
//!    [`RESULTS`]. The last word of its name comes from a matrix with one
//!    value. GitHub decides whether a job is skipped before it reads the
//!    matrix, so a required job that is skipped has another name, and the
//!    check that the branch rules wait for never reports.
//! 3. The job that runs the parts starts once for each part, by a matrix of
//!    the one variable `job` that lists exactly the parts. It has none of the
//!    keys that skip a job or hide its failure.
//! 4. That job has each step of [`Split::steps`] once, and that step is what
//!    the list says, but for its name and the version of its action: the whole
//!    script or the action, its `if`, and its variables or inputs. The only
//!    other steps are scripts with the `if` of a script on the list that one
//!    part alone runs, for which they prepare.

use yaml_rust2::parser::{Event, Parser};
use yaml_rust2::scanner::Marker;

/// The directory that GitHub reads workflows from.
pub const DIR: &str = ".github/workflows";

/// The trigger that rule 1 rejects.
const PULL_REQUEST_TARGET: &str = "pull_request_target";

/// The byte order mark, which is skipped at the start of a file.
const BOM: char = '\u{feff}';

/// Whether the repository-relative `path` names a workflow file.
pub fn is_workflow(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    below_dir(path) && (lower.ends_with(".yml") || lower.ends_with(".yaml"))
}

fn below_dir(path: &str) -> bool {
    path.strip_prefix(DIR)
        .is_some_and(|rest| rest.starts_with('/'))
}

/// Every workflow problem among the tracked entries.
pub fn check<'a, I>(tracked: I) -> Vec<String>
where
    I: IntoIterator<Item = (&'a str, Option<&'a [u8]>)>,
{
    let mut problems = Vec::new();
    for (path, content) in tracked {
        if path != DIR && !below_dir(path) {
            continue;
        }
        match content {
            None => problems.push(format!(
                "{path}: is not a regular file; {DIR} may only hold regular files"
            )),
            Some(_) if !is_workflow(path) => {}
            Some(bytes) => match std::str::from_utf8(bytes) {
                Ok(text) => problems.extend(check_file(path, text)),
                Err(_) => problems.push(format!("{path}: is not UTF-8")),
            },
        }
    }
    problems
}

/// Every problem of one workflow file.
fn check_file(path: &str, text: &str) -> Vec<String> {
    let text = text.strip_prefix(BOM).unwrap_or(text);
    let mut problems = Vec::new();
    let mentioned = mentions_target(text);
    if mentioned {
        problems.push(format!(
            "{path}: mentions `{PULL_REQUEST_TARGET}`; workflows must not use that trigger"
        ));
    }
    let unclear = unclear_characters(text);
    if !unclear.is_empty() {
        for (line, character) in unclear {
            problems.push(format!(
                "{path}:{line}: holds U+{:04X}, which YAML parsers do not read alike",
                u32::from(character)
            ));
        }
        return problems;
    }
    let root = match parse(text) {
        Ok(root) => root,
        Err(problem) => {
            problems.push(format!("{path}:{problem}"));
            return problems;
        }
    };
    if !mentioned {
        for line in target_lines(&root) {
            problems.push(format!(
                "{path}:{line}: a key or value decodes to `{PULL_REQUEST_TARGET}`; workflows must not use that trigger"
            ));
        }
    }
    let Value::Map(top) = &root.value else {
        problems.push(format!(
            "{path}:{}: the document is not a mapping",
            root.line
        ));
        return problems;
    };
    let pull_request = match get(top, "on") {
        Some(on) => match triggers(&on.value) {
            Ok(names) => names.into_iter().any(pull_request_trigger),
            Err(problem) => {
                problems.push(format!("{path}:{problem}"));
                true
            }
        },
        None => {
            problems.push(format!("{path}: has no `on` triggers"));
            true
        }
    };
    if pull_request {
        for entry in top
            .iter()
            .filter(|entry| entry.key != "on" && entry.key != "jobs")
        {
            for line in entry_references(entry) {
                problems.push(format!(
                    "{path}:{line}: the workflow `{}` references `secrets` in a workflow that runs on pull_request",
                    entry.key
                ));
            }
        }
    }
    let Some(jobs) = get(top, "jobs") else {
        problems.push(format!("{path}: has no `jobs`"));
        return problems;
    };
    let Value::Map(jobs) = &jobs.value.value else {
        problems.push(format!("{path}:{}: `jobs` is not a mapping", jobs.line));
        return problems;
    };
    for entry in jobs {
        let id = &entry.key;
        let Value::Map(job) = &entry.value.value else {
            problems.push(format!(
                "{path}:{}: job `{id}` is not a mapping",
                entry.line
            ));
            continue;
        };
        match get(job, "permissions") {
            None => problems.push(format!(
                "{path}:{}: job `{id}` has no `permissions` of its own",
                entry.line
            )),
            Some(permissions) if pull_request => {
                if let Some(problem) = grant_problem(&permissions.value) {
                    problems.push(format!(
                        "{path}:{}: job `{id}` {problem} in a workflow that runs on pull_request",
                        permissions.line
                    ));
                }
            }
            Some(_) => {}
        }
        if pull_request {
            for line in entry_references(entry) {
                problems.push(format!(
                    "{path}:{line}: job `{id}` references `secrets` in a workflow that runs on pull_request"
                ));
            }
        }
    }
    problems
}

/// The form of a workflow that runs a check in several jobs; see
/// [`check_split`]. `${{ matrix.job }}` stands for the part in its texts.
#[derive(Debug, Clone)]
pub struct Split {
    /// The path of the workflow.
    pub path: &'static str,
    /// The name of the job that the branch rules require: its start, and its
    /// last word.
    pub required: [&'static str; 2],
    /// The name of the job that runs a part.
    pub name: &'static str,
    /// The parts.
    pub parts: Vec<&'static str>,
    /// The steps of the job that runs a part.
    pub steps: Vec<Held>,
}

impl Split {
    /// The name that the branch rules require.
    fn required_name(&self) -> String {
        self.required.join(" ")
    }

    /// The name of the required job as the workflow has it.
    fn required_text(&self) -> String {
        format!("{} ${{{{ matrix.check }}}}", self.required[0])
    }
}

/// A step that the job of the parts has once.
#[derive(Debug, Clone)]
pub struct Held {
    pub runs: Runs,
    /// Its `if`.
    pub condition: Option<String>,
    /// The variables of a script, or the inputs of an action.
    pub inputs: Vec<(&'static str, &'static str)>,
}

/// What a step runs.
#[derive(Debug, Clone, Copy)]
pub enum Runs {
    /// The whole script.
    Script(&'static str),
    /// The action, without its version.
    Action(&'static str),
}

/// The `if` of a step that only the part `part` runs.
pub fn only_in(part: &str) -> String {
    format!("${{{{ matrix.job == '{part}' }}}}")
}

/// The variable of the required job that holds the results of the jobs that
/// it needs, and its value.
pub const RESULTS: (&str, &str) = ("RESULTS", "${{ join(needs.*.result, ' ') }}");

/// The script of the required job: it fails unless every result is `success`,
/// and when there is none.
pub const GATHER: &str = "\
echo \"results of the jobs: $RESULTS\"
set -- $RESULTS
if [ $# -eq 0 ]; then exit 1; fi
for result in \"$@\"; do
  if [ \"$result\" != success ]; then exit 1; fi
done
";

/// Every way in which the workflows among the tracked entries differ from the
/// form that `split` describes, as the module documentation lists it.
pub fn check_split<'a, I>(tracked: I, split: &Split) -> Vec<String>
where
    I: IntoIterator<Item = (&'a str, Option<&'a [u8]>)>,
{
    let mut problems = Vec::new();
    let mut seen = false;
    for (path, content) in tracked {
        if !is_workflow(path) {
            continue;
        }
        // What cannot be read is a problem of [`check`]; here it only matters
        // that the workflow of the split is there.
        let Some(root) = content
            .and_then(|bytes| std::str::from_utf8(bytes).ok())
            .and_then(|text| parse(text.strip_prefix(BOM).unwrap_or(text)).ok())
        else {
            continue;
        };
        let Some(jobs) = map(&root)
            .and_then(|top| get(top, "jobs"))
            .map(|e| &e.value)
        else {
            continue;
        };
        let jobs = map(jobs).unwrap_or_default();
        if path == split.path {
            seen = true;
            let top = map(&root).unwrap_or_default();
            let mut found = only(top, "the workflow", &["name", "on", "jobs"]);
            found.extend(split_problems(jobs, split));
            problems.extend(found.into_iter().map(|problem| format!("{path}:{problem}")));
        } else {
            for job in jobs {
                let what = match job_name(job) {
                    Some(name) if name == split.required_name() => "the name of",
                    Some(name) if name.contains("${{") => {
                        "a name with an expression, which could give that of"
                    }
                    _ => continue,
                };
                problems.push(format!(
                    "{path}:{}: job `{}` has {what} the required job of {}",
                    job.line, job.key, split.path
                ));
            }
        }
    }
    if !seen {
        problems.push(format!(
            "{}: is not a readable workflow with `jobs`, so nothing runs the required job `{}`",
            split.path,
            split.required_name()
        ));
    }
    problems
}

/// The problems of the jobs of the workflow of `split`, each starting with
/// its line.
fn split_problems(jobs: &[Entry], split: &Split) -> Vec<String> {
    let mut problems = Vec::new();
    let (required, others): (Vec<&Entry>, Vec<&Entry>) = jobs
        .iter()
        .partition(|job| job_name(job) == Some(&split.required_text()));
    let ids: Vec<&str> = others.iter().map(|job| job.key.as_str()).collect();
    match required[..] {
        [job] => problems.extend(gather_problems(job, &ids, split)),
        _ => problems.push(format!(
            " {} jobs have the name `{}`, which gives the one that the branch rules require, not one",
            required.len(),
            split.required_text()
        )),
    }
    let (parts, unknown): (Vec<&Entry>, Vec<&Entry>) = others
        .iter()
        .partition(|job| job_name(job) == Some(split.name));
    match parts[..] {
        [job] => problems.extend(part_problems(job, split)),
        _ => problems.push(format!(
            " {} jobs have the name `{}` and run the parts of the check, not one",
            parts.len(),
            split.name
        )),
    }
    problems.extend(unknown.iter().map(|job| {
        format!(
            "{}: job `{}` neither runs the parts of the check nor gathers their results",
            job.line, job.key
        )
    }));
    problems
}

/// The problems of the required job `job`, which has to need `ids`.
fn gather_problems(job: &Entry, ids: &[&str], split: &Split) -> Vec<String> {
    let keys = map(&job.value).unwrap_or_default();
    let what = format!("job `{}`", job.key);
    let mut problems = only(
        keys,
        &what,
        &[
            "name",
            "needs",
            "if",
            "strategy",
            "runs-on",
            "timeout-minutes",
            "permissions",
            "steps",
        ],
    );
    let line = job.line;
    if scalar(keys, "if") != Some("${{ always() }}") {
        problems.push(format!(
            "{line}: {what} has no `if: ${{{{ always() }}}}`, so that it is skipped when a job that it needs fails"
        ));
    }
    let strategy = inner(keys, "strategy");
    let matrix = inner(strategy, "matrix");
    problems.extend(only(strategy, &what, &["matrix"]));
    problems.extend(only(matrix, &what, &["check"]));
    if list(matrix, "check") != [split.required[1]] {
        problems.push(format!(
            "{line}: {what} has no matrix `check: [{}]`, which gives the name `{}`",
            split.required[1],
            split.required_name()
        ));
    }
    let needs = list(keys, "needs");
    for id in ids {
        if !needs.contains(id) {
            problems.push(format!("{line}: {what} does not need the job `{id}`"));
        }
    }
    let steps = steps(keys);
    let gathers = |step: &&[Entry]| {
        let env = inner(step, "env");
        env.len() == 1
            && scalar(env, RESULTS.0) == Some(RESULTS.1)
            && scalar(step, "run") == Some(GATHER)
    };
    match steps[..] {
        [step] if gathers(&step) => problems.extend(only(step, &what, &["name", "env", "run"])),
        _ => problems.push(format!(
            "{line}: {what} has to have one step, which runs `GATHER` of xtask/src/workflows.rs on `{}`",
            RESULTS.0
        )),
    }
    problems
}

/// The problems of `job`, which runs the parts of `split`.
fn part_problems(job: &Entry, split: &Split) -> Vec<String> {
    let keys = map(&job.value).unwrap_or_default();
    let what = format!("job `{}`", job.key);
    let line = job.line;
    let mut problems = only(
        keys,
        &what,
        &[
            "name",
            "strategy",
            "runs-on",
            "timeout-minutes",
            "permissions",
            "steps",
        ],
    );
    let strategy = inner(keys, "strategy");
    let matrix = inner(strategy, "matrix");
    problems.extend(only(strategy, &what, &["fail-fast", "matrix"]));
    problems.extend(only(matrix, &what, &["job"]));
    let started = list(matrix, "job");
    for part in &split.parts {
        let times = started.iter().filter(|name| *name == part).count();
        if times != 1 {
            problems.push(format!(
                "{line}: {what} starts `{part}` {times} times, not once"
            ));
        }
    }
    for name in started.iter().filter(|name| !split.parts.contains(*name)) {
        problems.push(format!(
            "{line}: {what} starts `{name}`, which is no part of the check"
        ));
    }
    let mut found = vec![0; split.steps.len()];
    for step in steps(keys) {
        problems.extend(step_problems(step, line, &what, split, &mut found));
    }
    for (held, found) in split.steps.iter().zip(found) {
        if found != 1 {
            let runs = match held.runs {
                Runs::Script(script) => format!("run `{script}`"),
                Runs::Action(action) => format!("use `{action}`"),
            };
            problems.push(format!(
                "{line}: {what} has {found} steps that {runs}, not one"
            ));
        }
    }
    problems
}

/// The problems of `step` of the job `what`, which starts at `line`. A step
/// that `split` lists is counted in `found`.
fn step_problems(
    step: &[Entry],
    line: usize,
    what: &str,
    split: &Split,
    found: &mut [usize],
) -> Vec<String> {
    let line = step.first().map_or(line, |entry| entry.line);
    let run = scalar(step, "run").map(str::trim_end);
    let uses = scalar(step, "uses").and_then(|uses| uses.split_once('@'));
    let condition = get(step, "if").map(|_| scalar(step, "if").unwrap_or_default());
    let held = split.steps.iter().position(|held| match held.runs {
        Runs::Script(script) => run == Some(script),
        Runs::Action(action) => uses.is_some_and(|(name, _)| name == action),
    });
    let Some(held) = held else {
        // A script that prepares for one that a part alone runs.
        let prepares = condition.is_some()
            && split.steps.iter().any(|held| {
                matches!(held.runs, Runs::Script(_)) && held.condition.as_deref() == condition
            });
        let Some(script) = run.filter(|_| prepares) else {
            let shown = run.or(scalar(step, "uses")).unwrap_or_default();
            return vec![format!(
                "{line}: {what} has a step that is not listed, with the `if` {}: `{}`",
                shown_condition(condition),
                shown.lines().next().unwrap_or_default()
            )];
        };
        let mut problems = only(step, what, &["name", "if", "shell", "run"]);
        if get(step, "shell").is_some() && scalar(step, "shell") != Some("bash") {
            problems.push(format!(
                "{line}: {what} runs a script with another shell than bash: `{}`",
                script.lines().next().unwrap_or_default()
            ));
        }
        return problems;
    };
    found[held] += 1;
    let held = &split.steps[held];
    let (runs, inputs) = match held.runs {
        Runs::Script(_) => ("run", "env"),
        Runs::Action(_) => ("uses", "with"),
    };
    let mut problems = only(step, what, &["name", "if", runs, inputs]);
    if condition != held.condition.as_deref() {
        problems.push(format!(
            "{line}: {what} has a step whose `if` is {}, not {}",
            shown_condition(condition),
            shown_condition(held.condition.as_deref())
        ));
    }
    let given = inner(step, inputs);
    problems.extend(only(
        given,
        &format!("`{inputs}` of a step of {what}"),
        &held
            .inputs
            .iter()
            .map(|(name, _)| *name)
            .collect::<Vec<_>>(),
    ));
    for (name, value) in &held.inputs {
        if scalar(given, name) != Some(value) {
            problems.push(format!(
                "{line}: {what} has a step whose `{name}` is not `{value}`"
            ));
        }
    }
    problems
}

/// An `if` as a message shows it.
fn shown_condition(condition: Option<&str>) -> String {
    condition.map_or("missing".to_string(), |text| format!("`{text}`"))
}

/// The keys of `entries` that are not among `allowed`, as problems of `what`.
fn only(entries: &[Entry], what: &str, allowed: &[&str]) -> Vec<String> {
    entries
        .iter()
        .filter(|entry| !allowed.contains(&entry.key.as_str()))
        .map(|entry| format!("{}: {what} has the key `{}`", entry.line, entry.key))
        .collect()
}

/// The entries of `node` if it is a mapping.
fn map(node: &Node) -> Option<&[Entry]> {
    match &node.value {
        Value::Map(entries) => Some(entries),
        _ => None,
    }
}

/// The text of `node` if it is a scalar.
fn text(node: &Node) -> Option<&str> {
    match &node.value {
        Value::Scalar(text) => Some(text),
        _ => None,
    }
}

/// The entries of the mapping at `key`; none if there is no mapping.
fn inner<'a>(entries: &'a [Entry], key: &str) -> &'a [Entry] {
    get(entries, key)
        .and_then(|entry| map(&entry.value))
        .unwrap_or_default()
}

/// The scalar at `key`.
fn scalar<'a>(entries: &'a [Entry], key: &str) -> Option<&'a str> {
    get(entries, key).and_then(|entry| text(&entry.value))
}

/// The scalars of the list at `key`; none if there is no list.
fn list<'a>(entries: &'a [Entry], key: &str) -> Vec<&'a str> {
    match get(entries, key).map(|list| &list.value.value) {
        Some(Value::Sequence(items)) => items.iter().filter_map(text).collect(),
        _ => Vec::new(),
    }
}

/// The name of a job.
fn job_name(job: &Entry) -> Option<&str> {
    scalar(map(&job.value)?, "name")
}

/// The steps of a job, each as its entries.
fn steps(job: &[Entry]) -> Vec<&[Entry]> {
    match get(job, "steps").map(|steps| &steps.value.value) {
        Some(Value::Sequence(steps)) => steps.iter().map(|s| map(s).unwrap_or_default()).collect(),
        _ => Vec::new(),
    }
}

/// Whether `text` contains `pull_request_target` in any letter case.
fn mentions_target(text: &str) -> bool {
    text.to_ascii_lowercase().contains(PULL_REQUEST_TARGET)
}

/// The characters of `text` that YAML parsers do not read alike, each with
/// its line. Lines end as in YAML: at a line feed, a carriage return and
/// line feed, or a carriage return alone.
fn unclear_characters(text: &str) -> Vec<(usize, char)> {
    let mut found = Vec::new();
    let mut line = 1;
    let mut characters = text.chars().peekable();
    while let Some(character) = characters.next() {
        match character {
            '\n' => line += 1,
            '\r' if characters.peek() != Some(&'\n') => line += 1,
            '\t' | '\r' => {}
            '\u{2028}' | '\u{2029}' | BOM | '\u{fffe}' | '\u{ffff}' => {
                found.push((line, character));
            }
            _ if character.is_control() => found.push((line, character)),
            _ => {}
        }
    }
    found
}

/// A YAML node and the line it starts on.
#[derive(Debug)]
struct Node {
    line: usize,
    value: Value,
}

#[derive(Debug)]
enum Value {
    Scalar(String),
    Sequence(Vec<Node>),
    Map(Vec<Entry>),
}

/// A mapping entry: a scalar key, the line of the key and the value.
#[derive(Debug)]
struct Entry {
    key: String,
    line: usize,
    value: Node,
}

fn get<'a>(map: &'a [Entry], key: &str) -> Option<&'a Entry> {
    map.iter().find(|entry| entry.key == key)
}

/// Parses one YAML document under the parser policy. An error starts with
/// the line it refers to, or with a space when it has none.
fn parse(text: &str) -> Result<Node, String> {
    let mut parser = Parser::new_from_str(text);
    let mut next = || {
        parser.next_token().map_err(|error| {
            format!(
                "{}: not valid YAML: {}",
                error.marker().line(),
                error.info()
            )
        })
    };
    let (event, _) = next()?;
    if event != Event::StreamStart {
        return Err(" not valid YAML: no stream start".to_string());
    }
    let (event, mark) = next()?;
    match event {
        Event::DocumentStart => {}
        Event::StreamEnd => return Err(" holds no YAML document".to_string()),
        _ => {
            return Err(format!(
                "{}: not valid YAML: no document start",
                mark.line()
            ));
        }
    }
    let (event, mark) = next()?;
    let root = node(&mut next, event, mark)?;
    let (event, mark) = next()?;
    if event != Event::DocumentEnd {
        return Err(format!("{}: not valid YAML: no document end", mark.line()));
    }
    let (event, mark) = next()?;
    if event != Event::StreamEnd {
        return Err(format!(
            "{}: holds more than one YAML document",
            mark.line()
        ));
    }
    Ok(root)
}

/// Builds the node that starts with `event` from the events that follow.
fn node<F>(next: &mut F, event: Event, mark: Marker) -> Result<Node, String>
where
    F: FnMut() -> Result<(Event, Marker), String>,
{
    let line = mark.line();
    let anchored = |anchor: usize| {
        if anchor == 0 {
            Ok(())
        } else {
            Err(format!("{line}: YAML anchors are not allowed"))
        }
    };
    let value = match event {
        Event::Alias(_) => return Err(format!("{line}: YAML aliases are not allowed")),
        Event::Scalar(text, _, anchor, _) => {
            anchored(anchor)?;
            Value::Scalar(text)
        }
        Event::SequenceStart(anchor, _) => {
            anchored(anchor)?;
            let mut items = Vec::new();
            loop {
                let (event, mark) = next()?;
                if event == Event::SequenceEnd {
                    break;
                }
                items.push(node(next, event, mark)?);
            }
            Value::Sequence(items)
        }
        Event::MappingStart(anchor, _) => {
            anchored(anchor)?;
            let mut entries: Vec<Entry> = Vec::new();
            loop {
                let (event, mark) = next()?;
                if event == Event::MappingEnd {
                    break;
                }
                let key = node(next, event, mark)?;
                let Value::Scalar(text) = key.value else {
                    return Err(format!("{}: mapping keys must be scalars", key.line));
                };
                if text == "<<" {
                    return Err(format!(
                        "{}: the YAML merge key `<<` is not allowed",
                        key.line
                    ));
                }
                if entries.iter().any(|entry| entry.key == text) {
                    return Err(format!("{}: the key `{text}` occurs twice", key.line));
                }
                let (event, mark) = next()?;
                let value = node(next, event, mark)?;
                entries.push(Entry {
                    key: text,
                    line: key.line,
                    value,
                });
            }
            Value::Map(entries)
        }
        _ => return Err(format!("{line}: not valid YAML: unexpected event")),
    };
    Ok(Node { line, value })
}

/// The event names of an `on` value: a scalar, a sequence of scalars or a
/// mapping keyed by event name. An `on` that names no event, or names an
/// event that is a YAML null, is an error.
fn triggers(on: &Node) -> Result<Vec<&str>, String> {
    let malformed = || {
        format!(
            "{}: `on` is not an event, a list of events or a mapping of events",
            on.line
        )
    };
    let names: Vec<&str> = match &on.value {
        Value::Scalar(name) => vec![name.as_str()],
        Value::Sequence(items) => items
            .iter()
            .map(|item| match &item.value {
                Value::Scalar(name) => Ok(name.as_str()),
                _ => Err(malformed()),
            })
            .collect::<Result<_, _>>()?,
        Value::Map(entries) => entries.iter().map(|entry| entry.key.as_str()).collect(),
    };
    if names.is_empty() || names.iter().any(|name| is_null(name)) {
        return Err(format!(
            "{}: `on` is empty or names an empty event",
            on.line
        ));
    }
    Ok(names)
}

/// Whether the scalar `text` reads as a YAML null: empty, `~` or `null` in
/// one of its spellings. The style of the scalar is not kept, so a quoted
/// `"null"` counts too.
fn is_null(text: &str) -> bool {
    matches!(text, "" | "~" | "null" | "Null" | "NULL")
}

/// Whether the trigger `name` makes rule 3 apply: it is `pull_request` in
/// any letter case, or a trigger that rule 1 rejects.
fn pull_request_trigger(name: &str) -> bool {
    name.eq_ignore_ascii_case("pull_request") || mentions_target(name)
}

/// The lines of the keys and scalars in `node` whose decoded text mentions
/// `pull_request_target`.
fn target_lines(node: &Node) -> Vec<usize> {
    match &node.value {
        Value::Scalar(text) => {
            if mentions_target(text) {
                vec![node.line]
            } else {
                Vec::new()
            }
        }
        Value::Sequence(items) => items.iter().flat_map(target_lines).collect(),
        Value::Map(entries) => entries
            .iter()
            .flat_map(|entry| {
                let key = mentions_target(&entry.key).then_some(entry.line);
                key.into_iter().chain(target_lines(&entry.value))
            })
            .collect(),
    }
}

/// Why a `permissions` value is not acceptable in a workflow that runs on
/// pull requests: it grants write access, or it is not one of `read-all`,
/// a mapping of permissions to `read` or `none`, or `{}`.
fn grant_problem(permissions: &Node) -> Option<String> {
    let unknown = || {
        Some(
            "has a `permissions` value other than `read-all` or a mapping to `read` and `none`"
                .to_string(),
        )
    };
    match &permissions.value {
        Value::Scalar(text) if text == "read-all" => None,
        Value::Scalar(text) if text == "write-all" => {
            Some("requests write access (`write-all`)".to_string())
        }
        Value::Map(entries) => {
            for entry in entries {
                match &entry.value.value {
                    Value::Scalar(level) if level == "read" || level == "none" => {}
                    Value::Scalar(level) if level == "write" => {
                        return Some(format!("requests write access (`{}: write`)", entry.key));
                    }
                    _ => return unknown(),
                }
            }
            None
        }
        _ => unknown(),
    }
}

/// The lines of `entry`, its key and its value, that reference the `secrets`
/// context, each line once.
fn entry_references(entry: &Entry) -> Vec<usize> {
    let mut lines = Vec::new();
    if entry.key.eq_ignore_ascii_case("secrets") || names_secrets(&entry.key, false) {
        lines.push(entry.line);
    }
    lines.extend(secret_references(&entry.value, entry.key == "if"));
    lines.dedup();
    lines
}

/// The lines of `node` that reference the `secrets` context, each line once.
/// `condition` marks the value of an `if` key, which is an expression as a
/// whole.
fn secret_references(node: &Node, condition: bool) -> Vec<usize> {
    let mut lines: Vec<usize> = match &node.value {
        Value::Scalar(text) => {
            if names_secrets(text, condition) {
                vec![node.line]
            } else {
                Vec::new()
            }
        }
        Value::Sequence(items) => items
            .iter()
            .flat_map(|item| secret_references(item, false))
            .collect(),
        Value::Map(entries) => entries.iter().flat_map(entry_references).collect(),
    };
    // The nodes are visited in the order of the text, so a repeated line
    // follows the first.
    lines.dedup();
    lines
}

/// Whether `text` names the `secrets` context inside a `${{ }}` expression,
/// or anywhere when `expression` says that the whole text is one.
fn names_secrets(text: &str, expression: bool) -> bool {
    if expression {
        return names_context(text);
    }
    expressions(text).into_iter().any(names_context)
}

/// The bodies of the `${{ }}` expressions in `text`. A `}}` inside a quoted
/// string does not end an expression, and an expression that is not closed
/// runs to the end of the text.
fn expressions(text: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("${{") {
        let body = &rest[start + 3..];
        let bytes = body.as_bytes();
        let mut quoted = false;
        let mut end = body.len();
        for (at, byte) in bytes.iter().enumerate() {
            match byte {
                b'\'' => quoted = !quoted,
                b'}' if !quoted && bytes.get(at + 1) == Some(&b'}') => {
                    end = at;
                    break;
                }
                _ => {}
            }
        }
        found.push(&body[..end]);
        rest = &body[end..];
    }
    found
}

/// Whether the expression `text` uses `secrets` as a context name: not as a
/// part of a longer name and not as a property after a dot.
fn names_context(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    let name_char = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    lower.match_indices("secrets").any(|(at, word)| {
        let before = lower[..at].chars().next_back();
        let after = lower[at + word.len()..].chars().next();
        !before.is_some_and(|c| name_char(c) || c == '.') && !after.is_some_and(name_char)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A workflow that every rule accepts, in the form the repository uses.
    /// The line numbers in the expected messages below refer to this text.
    const VALID: &str = "\
name: check

on:
  pull_request:
    branches: [main]
  push:
    branches: [main]

env:
  CARGO_TERM_COLOR: never

jobs:
  check:
    name: cargo xtask check
    runs-on: ubuntu-24.04-arm
    permissions:
      contents: read
    steps:
      - uses: actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1 # v7.0.1
        with:
          ref: ${{ github.event.pull_request.head.sha || github.sha }}
          persist-credentials: false
      - name: Run
        if: ${{ github.token != '' }}
        run: |
          echo \"no secrets are used here\"
          cargo xtask check
";

    /// The script line of `VALID`.
    const SCRIPT: &str = "          cargo xtask check\n";

    const PATH: &str = ".github/workflows/check.yml";

    fn problems(text: &str) -> Vec<String> {
        check([(PATH, Some(text.as_bytes()))])
    }

    fn assert_one(text: &str, expected: &str) {
        let found = problems(text);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].starts_with(PATH), "{found:?}");
        assert!(found[0].contains(expected), "{found:?}");
    }

    fn with_script(script: &str) -> String {
        assert!(VALID.contains(SCRIPT));
        VALID.replace(SCRIPT, &format!("          {script}\n"))
    }

    #[test]
    fn the_valid_workflow_passes() {
        assert_eq!(problems(VALID), Vec::<String>::new());
    }

    #[test]
    fn a_workflow_without_pull_request_may_request_write_access_and_secrets() {
        let text = VALID
            .replace("  pull_request:\n    branches: [main]\n", "")
            .replace("contents: read", "contents: write")
            .replace("github.token", "secrets.GITHUB_TOKEN");
        assert_eq!(problems(&text), Vec::<String>::new());
    }

    #[test]
    fn reads_every_workflow_file_below_the_directory() {
        assert!(is_workflow(".github/workflows/check.yml"));
        assert!(is_workflow(".github/workflows/nested/deep/release.YAML"));
        assert!(!is_workflow(".github/workflows/README.md"));
        assert!(!is_workflow(".github/workflows-old/check.yml"));
        assert!(!is_workflow(".github/check.yml"));
        let broken = b"jobs: [".as_slice();
        let found = check([
            (".github/workflows/nested/a.yaml", Some(broken)),
            (".github/workflows/notes.txt", Some(broken)),
            (".github/workflows-old/check.yml", Some(broken)),
            ("docs/example.yml", Some(broken)),
        ]);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(
            found[0].starts_with(".github/workflows/nested/a.yaml:"),
            "{found:?}"
        );
    }

    #[test]
    fn rejects_links_submodules_and_non_utf8_files() {
        let found = check([
            (".github/workflows", None),
            (".github/workflows/linked.yml", None),
            (
                ".github/workflows/bytes.yml",
                Some(b"on: push\xff".as_slice()),
            ),
            (".github/assets/link.svg", None),
        ]);
        assert_eq!(found.len(), 3, "{found:?}");
        assert!(found[0].contains("not a regular file"), "{found:?}");
        assert!(found[1].contains("not a regular file"), "{found:?}");
        assert!(found[2].ends_with("is not UTF-8"), "{found:?}");
    }

    // Rule 1: `pull_request_target` anywhere in the text.

    #[test]
    fn rejects_pull_request_target() {
        assert_one(
            &VALID.replace("  push:\n", "  pull_request_target:\n"),
            "mentions `pull_request_target`",
        );
    }

    #[test]
    fn rejects_pull_request_target_in_a_comment_and_in_any_case() {
        assert_one(
            &format!("# Pull_Request_Target is not used.\n{VALID}"),
            "mentions `pull_request_target`",
        );
    }

    #[test]
    fn rejects_pull_request_target_spelled_with_escapes() {
        let jobs = "jobs:\n  a:\n    permissions: {}\n";
        for (on, line) in [
            ("on:\n  \"pull_request_\\x74arget\":\n", 2),
            ("on: \"PULL_REQUEST\\u005fTARGET\"\n", 1),
            ("on: [push, \"pull_request_\\\n  target\"]\n", 1),
        ] {
            assert_one(
                &format!("{on}{jobs}"),
                &format!(":{line}: a key or value decodes to `pull_request_target`"),
            );
        }
    }

    #[test]
    fn an_escaped_pull_request_target_trigger_is_checked_as_pull_request() {
        let found = problems(
            "on: \"pull_request\\u005ftarget\"\njobs:\n  a:\n    permissions: write-all\n",
        );
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(found[0].contains(":1: a key or value decodes"), "{found:?}");
        assert!(
            found[1].contains(":4: job `a` requests write access (`write-all`)"),
            "{found:?}"
        );
    }

    // Rule 2: every job has its own `permissions`.

    #[test]
    fn rejects_a_job_without_its_own_permissions() {
        let text = VALID
            .replace("    permissions:\n      contents: read\n", "")
            .replace("env:\n", "permissions:\n  contents: read\n\nenv:\n");
        assert_one(&text, ":16: job `check` has no `permissions` of its own");
    }

    #[test]
    fn rejects_a_workflow_without_jobs_or_triggers() {
        assert_one("on: push\n", "has no `jobs`");
        assert_one("on: push\njobs: [a]\n", ":2: `jobs` is not a mapping");
        assert_one(
            "on: push\njobs:\n  a: run\n",
            ":3: job `a` is not a mapping",
        );
        assert_one("jobs:\n  a:\n    permissions: {}\n", "has no `on` triggers");
    }

    // Rule 3: no write access and no secrets on pull requests.

    #[test]
    fn rejects_write_access_in_a_pull_request_workflow() {
        assert_one(
            &VALID.replace("contents: read", "contents: write"),
            ":16: job `check` requests write access (`contents: write`)",
        );
    }

    #[test]
    fn rejects_secrets_in_a_pull_request_workflow() {
        assert_one(
            &VALID.replace("github.token", "secrets.GITHUB_TOKEN"),
            ":24: job `check` references `secrets`",
        );
    }

    #[test]
    fn rejects_each_form_of_write_access() {
        let with = |permissions: &str| {
            VALID.replace("    permissions:\n      contents: read\n", permissions)
        };
        assert_one(&with("    permissions: write-all\n"), "(`write-all`)");
        assert_one(
            &with("    permissions:\n      contents: read\n      id-token: write\n"),
            "(`id-token: write`)",
        );
        assert_one(&with("    permissions: write\n"), "other than `read-all`");
        assert_one(
            &with("    permissions:\n      contents: ${{ inputs.level }}\n"),
            "other than `read-all`",
        );
        for accepted in [
            "    permissions: read-all\n",
            "    permissions: {}\n",
            "    permissions:\n      contents: read\n      checks: none\n",
        ] {
            assert_eq!(
                problems(&with(accepted)),
                Vec::<String>::new(),
                "{accepted}"
            );
        }
    }

    #[test]
    fn rejects_each_form_of_secrets_reference() {
        let workflow_env = VALID.replace("CARGO_TERM_COLOR: never", "TOKEN: ${{ secrets.TOKEN }}");
        assert_one(
            &workflow_env,
            ":10: the workflow `env` references `secrets`",
        );
        for key in ["run-name", "concurrency"] {
            assert_one(
                &VALID.replace("\non:", &format!("\n{key}: ${{{{ secrets.X }}}}\non:")),
                &format!(":3: the workflow `{key}` references `secrets`"),
            );
        }
        let in_job = [
            VALID.replace(
                "    runs-on:",
                "    env:\n      TOKEN: ${{ secrets.TOKEN }}\n    runs-on:",
            ),
            VALID.replace(
                "${{ github.token != '' }}",
                "github.token != '' && secrets.X",
            ),
            VALID.replace("    runs-on:", "    secrets: inherit\n    runs-on:"),
            // The key and the value on one line are reported once.
            VALID.replace(
                "    runs-on:",
                "    secrets: ${{ secrets.X }}\n    runs-on:",
            ),
            with_script("echo ${{ toJSON(secrets) }}"),
            with_script("echo ${{ format('}}', SECRETS['X']) }}"),
            with_script("echo ${{ github.sha }} ${{ secrets.X"),
        ];
        for text in in_job {
            assert_one(&text, "job `check` references `secrets`");
        }
        for accepted in [
            "echo ${{ inputs.secrets }}",
            "echo ${{ github.secrets_count }}",
            "echo secrets without an expression",
        ] {
            assert_eq!(
                problems(&with_script(accepted)),
                Vec::<String>::new(),
                "{accepted}"
            );
        }
        // The secrets that a reusable workflow declares below `on` are not
        // references.
        let declared = VALID.replace(
            "  push:\n",
            "  workflow_call:\n    secrets:\n      TOKEN:\n        required: false\n  push:\n",
        );
        assert_eq!(problems(&declared), Vec::<String>::new());
    }

    #[test]
    fn a_secrets_literal_or_a_key_named_secrets_counts_as_a_reference() {
        // Neither reads the context, but the rule fails closed rather than
        // parse expressions and action inputs.
        for text in [
            VALID.replace(
                "${{ github.token != '' }}",
                "contains(github.event.pull_request.labels.*.name, 'secrets')",
            ),
            VALID.replace(
                "    runs-on:",
                "    env:\n      SECRETS: none\n    runs-on:",
            ),
            VALID.replace(
                "          persist-credentials: false\n",
                "          persist-credentials: false\n          secrets: none\n",
            ),
        ] {
            assert_one(&text, "job `check` references `secrets`");
        }
    }

    #[test]
    fn reads_every_form_of_on() {
        let jobs = "jobs:\n  a:\n    permissions:\n      contents: write\n";
        for on in [
            "on: pull_request\n",
            "on: [push, pull_request]\n",
            "\"on\":\n  pull_request:\n    branches: [main]\n",
            "on: [push, PULL_REQUEST]\n",
            "on: \"pull_\\x72equest\"\n",
        ] {
            assert_one(&format!("{on}{jobs}"), "requests write access");
        }
        for on in [
            "on: push\n",
            "on: [push, workflow_dispatch]\n",
            "on:\n  pull_request_review:\n",
        ] {
            assert_eq!(
                problems(&format!("{on}{jobs}")),
                Vec::<String>::new(),
                "{on}"
            );
        }
        assert_one(
            "on: [[pull_request]]\njobs:\n  a:\n    permissions: {}\n",
            ":1: `on` is not an event",
        );
    }

    #[test]
    fn an_empty_on_is_reported_and_checked_as_pull_request() {
        let jobs = "jobs:\n  a:\n    permissions: write-all\n";
        for on in [
            "on:\n",
            "on: ~\n",
            "on: null\n",
            "on: NULL\n",
            "on: ''\n",
            "on: []\n",
            "on: {}\n",
            "on: [push, null]\n",
            "on:\n  ~:\n",
        ] {
            let found = problems(&format!("{on}{jobs}"));
            assert_eq!(found.len(), 2, "{on:?}: {found:?}");
            assert!(
                found[0].contains("`on` is empty or names an empty event"),
                "{on:?}: {found:?}"
            );
            assert!(
                found[1].contains("job `a` requests write access (`write-all`)"),
                "{on:?}: {found:?}"
            );
        }
    }

    // Parser policy.

    /// `VALID` with a comment line 9 that holds `character`.
    fn with_comment(character: char) -> String {
        VALID.replace("\nenv:", &format!("\n# a{character}comment\nenv:"))
    }

    #[test]
    fn rejects_a_nul_character_even_in_a_comment() {
        // `yaml-rust2` ends the input at U+0000, so it would not see the job
        // after it.
        assert_one(&with_comment('\0'), ":9: holds U+0000");
    }

    #[test]
    fn rejects_line_breaks_of_yaml_1_1_even_in_a_comment() {
        for (character, code) in [
            ('\u{2028}', "U+2028"),
            ('\u{2029}', "U+2029"),
            ('\u{85}', "U+0085"),
        ] {
            assert_one(&with_comment(character), &format!(":9: holds {code}"));
        }
    }

    #[test]
    fn rejects_other_unclear_characters() {
        for (character, code) in [
            ('\u{1b}', "U+001B"),
            ('\u{7f}', "U+007F"),
            ('\u{9b}', "U+009B"),
            ('\u{feff}', "U+FEFF"),
            ('\u{fffe}', "U+FFFE"),
        ] {
            assert_one(&with_comment(character), &format!(":9: holds {code}"));
        }
        // A carriage return ends a line with or without a line feed.
        for text in [
            "on: push\r\njobs: {}\r\n#\u{1b}\r\n",
            "on: push\rjobs: {}\r#\u{1b}\r",
        ] {
            assert_one(text, ":3: holds U+001B");
        }
    }

    #[test]
    fn accepts_tabs_line_ends_and_one_leading_byte_order_mark() {
        for text in [
            with_comment('\t'),
            VALID.replace('\n', "\r\n"),
            format!("{BOM}{VALID}"),
        ] {
            assert_eq!(problems(&text), Vec::<String>::new(), "{text:?}");
        }
        assert_one(&format!("{BOM}{BOM}{VALID}"), ":1: holds U+FEFF");
    }

    #[test]
    fn rejects_anchors() {
        // The parser places a block mapping at its first key, below the anchor.
        assert_one(
            &VALID.replace("    permissions:\n", "    permissions: &read\n"),
            ":17: YAML anchors are not allowed",
        );
        assert_one(
            "on: &push push\njobs: {}\n",
            ":1: YAML anchors are not allowed",
        );
        assert_one(
            "on: push\njobs: &jobs {}\n",
            ":2: YAML anchors are not allowed",
        );
    }

    #[test]
    fn rejects_aliases() {
        // An alias needs an anchor before it, which is rejected first, or it
        // names no anchor, which the parser rejects.
        assert_one(
            "on: push\njobs: {}\nenv:\n  A: &a x\n  B: *a\n",
            ":4: YAML anchors are not allowed",
        );
        assert_one("on: push\njobs: *jobs\n", ":2: not valid YAML");
        // So the parser never yields an alias to `node`; give it one directly.
        let (_, mark) = Parser::new_from_str("")
            .next_token()
            .expect("a stream start");
        let mut next = || Ok((Event::MappingEnd, mark));
        let alias = node(&mut next, Event::Alias(1), mark);
        assert!(alias.is_err_and(|problem| problem.ends_with("YAML aliases are not allowed")),);
    }

    #[test]
    fn rejects_merge_keys() {
        assert_one(
            &VALID.replace("      contents: read\n", "      <<: {contents: read}\n"),
            ":17: the YAML merge key `<<` is not allowed",
        );
    }

    #[test]
    fn rejects_duplicate_keys() {
        assert_one(
            &VALID.replace("    runs-on:", "    permissions: write-all\n    runs-on:"),
            ":17: the key `permissions` occurs twice",
        );
        assert_one(
            &VALID.replace("\non:", "\n'on': push\non:"),
            ":4: the key `on` occurs twice",
        );
    }

    #[test]
    fn rejects_complex_keys_several_documents_and_invalid_yaml() {
        assert_one("? [a]\n: b\n", ":1: mapping keys must be scalars");
        assert_one(
            "on: push\n---\njobs: {}\n",
            ":2: holds more than one YAML document",
        );
        assert_one("", "holds no YAML document");
        assert_one("- on\n", ":1: the document is not a mapping");
        assert_one("on: [push\n", "not valid YAML");
    }

    // The check that is split into jobs.

    /// A workflow in the form that [`check_split`] accepts.
    const SPLIT: &str = "\
name: check

on:
  pull_request:
    branches: [main]

jobs:
  part:
    name: cargo xtask check --job ${{ matrix.job }}
    strategy:
      fail-fast: false
      matrix:
        job: [one, two]
    runs-on: ubuntu-24.04-arm
    timeout-minutes: 30
    permissions:
      contents: read
    steps:
      - name: Check out
        uses: actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1
        with:
          ref: ${{ github.sha }}
      - name: Install the toolchain
        run: rustup toolchain install
      - name: Run the part
        env:
          CHECK_BASE: ${{ github.event.before }}
        run: cargo xtask check --job ${{ matrix.job }}
      - name: Prepare the smoke test
        if: ${{ matrix.job == 'two' }}
        shell: bash
        run: |
          set -euo pipefail
          install smoke
      - name: Run the smoke test
        if: ${{ matrix.job == 'two' }}
        run: smoke --ignored
      - name: Upload the receipt
        if: ${{ always() }}
        uses: actions/upload-artifact@cf430e030ddbb5b0abf93d22962f4752f3646cd9
        with:
          name: check-receipt-${{ matrix.job }}-${{ github.sha }}

  check:
    name: cargo xtask ${{ matrix.check }}
    needs: [part]
    if: ${{ always() }}
    strategy:
      matrix:
        check: [check]
    runs-on: ubuntu-24.04-arm
    timeout-minutes: 5
    permissions: {}
    steps:
      - name: Require every job to have succeeded
        env:
          RESULTS: ${{ join(needs.*.result, ' ') }}
        run: |
          echo \"results of the jobs: $RESULTS\"
          set -- $RESULTS
          if [ $# -eq 0 ]; then exit 1; fi
          for result in \"$@\"; do
            if [ \"$result\" != success ]; then exit 1; fi
          done
";

    fn sample() -> Split {
        Split {
            path: PATH,
            required: ["cargo xtask", "check"],
            name: "cargo xtask check --job ${{ matrix.job }}",
            parts: vec!["one", "two"],
            steps: vec![
                Held {
                    runs: Runs::Action("actions/checkout"),
                    condition: None,
                    inputs: vec![("ref", "${{ github.sha }}")],
                },
                Held {
                    runs: Runs::Script("rustup toolchain install"),
                    condition: None,
                    inputs: Vec::new(),
                },
                Held {
                    runs: Runs::Script("cargo xtask check --job ${{ matrix.job }}"),
                    condition: None,
                    inputs: vec![("CHECK_BASE", "${{ github.event.before }}")],
                },
                Held {
                    runs: Runs::Script("smoke --ignored"),
                    condition: Some(only_in("two")),
                    inputs: Vec::new(),
                },
                Held {
                    runs: Runs::Action("actions/upload-artifact"),
                    condition: Some("${{ always() }}".to_string()),
                    inputs: vec![("name", "check-receipt-${{ matrix.job }}-${{ github.sha }}")],
                },
            ],
        }
    }

    /// The problems of the split once `SPLIT` has `old`, which occurs once,
    /// replaced with `new`.
    fn split_with(old: &str, new: &str) -> Vec<String> {
        assert_eq!(SPLIT.matches(old).count(), 1, "`{old}`");
        let text = SPLIT.replace(old, new);
        check_split([(PATH, Some(text.as_bytes()))], &sample())
    }

    fn assert_split(old: &str, new: &str, expected: &[&str]) {
        let found = split_with(old, new);
        assert_eq!(found.len(), expected.len(), "`{new}`: {found:?}");
        for (found, expected) in found.iter().zip(expected) {
            assert!(found.starts_with(&format!("{PATH}:")), "{found}");
            assert!(found.contains(expected), "{found}");
        }
    }

    #[test]
    fn the_sample_of_a_split_check_passes_both_checks() {
        assert_eq!(problems(SPLIT), Vec::<String>::new());
        let found = check_split([(PATH, Some(SPLIT.as_bytes()))], &sample());
        assert_eq!(found, Vec::<String>::new());
    }

    /// Runs the script of the required job of the workflow `text` as GitHub
    /// does, with `results` as the results of the jobs that it needs.
    fn gathered(text: &str, results: &str) -> bool {
        let root = parse(text).unwrap();
        let jobs = inner(map(&root).unwrap(), "jobs");
        let required = jobs
            .iter()
            .find(|job| job_name(job) == Some(&sample().required_text()))
            .unwrap();
        let script = scalar(steps(map(&required.value).unwrap())[0], "run").unwrap();
        let output = std::process::Command::new("bash")
            .args(["-e", "-c", script])
            .env(RESULTS.0, results)
            .output()
            .unwrap();
        output.status.success()
    }

    #[test]
    fn the_required_job_passes_only_when_every_job_succeeded() {
        let root = crate::repo::root();
        let tracked = std::fs::read_to_string(root.join(PATH)).unwrap();
        for text in [SPLIT, &tracked] {
            assert!(gathered(text, "success"));
            assert!(gathered(text, "success success"));
            for result in ["failure", "cancelled", "skipped"] {
                assert!(!gathered(text, result), "{result}");
                assert!(!gathered(text, &format!("{result} success")), "{result}");
                assert!(!gathered(text, &format!("success {result}")), "{result}");
            }
            assert!(!gathered(text, "") && !gathered(text, "  "));
        }
    }

    #[test]
    fn the_required_job_always_runs() {
        let always = "    needs: [part]\n    if: ${{ always() }}\n";
        for (without, line) in [
            ("    needs: [part]\n", "has no `if: ${{ always() }}`"),
            (
                "    needs: [part]\n    if: ${{ !cancelled() }}\n",
                "has no `if",
            ),
            (
                "    needs: [part]\n    if: ${{ success() }}\n",
                "has no `if",
            ),
        ] {
            assert_split(always, without, &[line]);
        }
    }

    #[test]
    fn the_required_job_needs_every_other_job() {
        assert_split(
            "needs: [part]",
            "needs: []",
            &["does not need the job `part`"],
        );
        assert_split("    needs: [part]\n", "", &["does not need the job `part`"]);
        // A job that the required one does not need, and that runs no part.
        let job = "  extra:\n    permissions: {}\n    steps: []\n";
        assert_split(
            "jobs:\n",
            &format!("jobs:\n{job}"),
            &["does not need the job `extra`", "job `extra` neither runs"],
        );
    }

    #[test]
    fn one_job_has_the_required_name() {
        // Without the matrix, a required job that is skipped has the name too.
        for name in ["cargo xtask chekc", "cargo xtask check"] {
            assert_split(
                "    name: cargo xtask ${{ matrix.check }}\n",
                &format!("    name: {name}\n"),
                &[
                    "0 jobs have the name `cargo xtask ${{ matrix.check }}`",
                    "job `check` neither runs",
                ],
            );
        }
        let matrix = "    strategy:\n      matrix:\n        check: [check]\n";
        let message = "has no matrix `check: [check]`, which gives the name `cargo xtask check`";
        assert_split(matrix, "", &[message]);
        assert_split("[check]", "[chekc]", &[message]);
        assert_split("[check]", "[check, other]", &[message]);
        assert_split(
            "[check]",
            "[check]\n        exclude: [{check: check}]",
            &["has the key `exclude`"],
        );
        assert_split(
            matrix,
            &format!("{matrix}      max-parallel: 1\n"),
            &["has the key `max-parallel`"],
        );
        // The same name in another workflow would report a result of its own
        // for the required check.
        let with_other = |name: &str| {
            let other = format!("on: push\njobs:\n  a:\n    name: {name}\n    permissions: {{}}\n");
            check_split(
                [
                    (PATH, Some(SPLIT.as_bytes())),
                    (".github/workflows/other.yml", Some(other.as_bytes())),
                ],
                &sample(),
            )
        };
        assert_eq!(with_other("security advisories"), Vec::<String>::new());
        assert_eq!(
            with_other("cargo xtask check"),
            [
                ".github/workflows/other.yml:3: job `a` has the name of the required job of .github/workflows/check.yml"
            ]
        );
        assert_eq!(
            with_other("cargo xtask ${{ 'check' }}"),
            [
                ".github/workflows/other.yml:3: job `a` has a name with an expression, which could give that of the required job of .github/workflows/check.yml"
            ]
        );
    }

    #[test]
    fn the_required_job_runs_the_script_that_the_tests_run() {
        let message = "has to have one step, which runs `GATHER`";
        for (old, new) in [
            ("join(needs.*.result, ' ')", "needs.part.outputs.result"),
            ("success ]; then exit 1", "success ]; then exit 0"),
            (
                "          for result in",
                "          exit 0\n          for result in",
            ),
            ("-eq 0 ]; then exit 1", "-eq 0 ]; then exit 0"),
            (
                "          RESULTS: $",
                "          OTHER: a\n          RESULTS: $",
            ),
        ] {
            assert_split(old, new, &[message]);
        }
        assert_split(
            "          done\n",
            "          done\n      - run: echo done\n",
            &[message],
        );
        let step = "      - name: Require every job to have succeeded\n";
        assert_split(
            step,
            &format!("{step}        continue-on-error: true\n"),
            &["has the key `continue-on-error`"],
        );
    }

    #[test]
    fn no_job_may_hide_its_failure_or_be_skipped() {
        let part = "    strategy:\n      fail-fast: false\n";
        for key in [
            "continue-on-error: true",
            "if: ${{ false }}",
            "needs: [other]",
            "defaults: {run: {shell: 'true {0}'}}",
        ] {
            let name = key.split(':').next().unwrap();
            assert_split(
                part,
                &format!("    {key}\n{part}"),
                &[&format!("job `part` has the key `{name}`")],
            );
        }
        let required = "    timeout-minutes: 5\n";
        assert_split(
            required,
            &format!("{required}    continue-on-error: true\n"),
            &["job `check` has the key `continue-on-error`"],
        );
        assert_split(
            "jobs:\n",
            "defaults: {run: {shell: 'true {0}'}}\njobs:\n",
            &["the workflow has the key `defaults`"],
        );
    }

    #[test]
    fn no_script_may_hide_its_failure_or_be_skipped() {
        let step = "      - name: Run the part\n";
        assert_split(
            step,
            &format!("{step}        continue-on-error: true\n"),
            &["has the key `continue-on-error`"],
        );
        assert_split(
            step,
            &format!("{step}        if: ${{{{ false }}}}\n"),
            &["has a step whose `if` is `${{ false }}`, not missing"],
        );
        assert_split(
            step,
            &format!("{step}        shell: 'true {{0}}'\n"),
            &["has the key `shell`"],
        );
        assert_split(
            "shell: bash",
            "shell: 'true {0}'",
            &["runs a script with another shell than bash: `set -euo pipefail`"],
        );
        let prepare = "      - name: Prepare the smoke test\n";
        assert_split(
            prepare,
            &format!("{prepare}        continue-on-error: true\n"),
            &["has the key `continue-on-error`"],
        );
        let upload = "      - name: Upload the receipt\n";
        assert_split(
            upload,
            &format!("{upload}        continue-on-error: true\n"),
            &["has the key `continue-on-error`"],
        );
    }

    #[test]
    fn the_matrix_starts_every_part_once_and_no_other() {
        assert_split("[one, two]", "[one]", &["starts `two` 0 times"]);
        assert_split("[one, two]", "[one, two, two]", &["starts `two` 2 times"]);
        assert_split(
            "[one, two]",
            "[one, two, three]",
            &["starts `three`, which is no part"],
        );
        assert_split(
            "[one, two]",
            "[one, two]\n        exclude: [{job: two}]",
            &["has the key `exclude`"],
        );
    }

    #[test]
    fn a_part_runs_its_script_and_the_listed_ones_once() {
        let run = "        run: cargo xtask check --job ${{ matrix.job }}\n";
        assert_split(
            run,
            "        run: cargo xtask check --job one\n",
            &[
                "has a step that is not listed, with the `if` missing: `cargo xtask check --job one`",
                "has 0 steps that run `cargo xtask check --job",
            ],
        );
        // Twice, the second time without its variable.
        assert_split(
            run,
            &format!("{run}      - {}", run.trim_start()),
            &[
                "has a step whose `CHECK_BASE` is not",
                "has 2 steps that run `cargo xtask check --job",
            ],
        );
        assert_split(
            "        if: ${{ matrix.job == 'two' }}\n        run: smoke --ignored\n",
            "        if: ${{ matrix.job == 'one' }}\n        run: smoke --ignored\n",
            &[
                "has a step whose `if` is `${{ matrix.job == 'one' }}`, not `${{ matrix.job == 'two' }}`",
            ],
        );
    }

    #[test]
    fn a_listed_script_counts_only_as_a_whole() {
        let run = "        run: smoke --ignored\n";
        for script in [
            "smoke",
            "'# smoke --ignored'",
            "smoke --ignored || true",
            "exit 0; smoke --ignored",
            "smoke --ignored --no-run",
        ] {
            assert_split(
                run,
                &format!("        run: {script}\n"),
                &["has 0 steps that run `smoke --ignored`"],
            );
        }
        assert_split(run, "", &["is not listed", "has 0 steps that run `smoke"]);
    }

    #[test]
    fn only_a_script_that_prepares_for_a_listed_one_is_not_listed_itself() {
        let condition = "        if: ${{ matrix.job == 'two' }}\n        shell: bash\n";
        for other in [
            "",
            "        if: ${{ matrix.job == 'one' }}\n",
            "        if: ${{ always() }}\n",
        ] {
            assert_split(
                condition,
                other,
                &["has a step that is not listed, with the `if` "],
            );
        }
        assert_split(
            "      - name: Run the part\n",
            "      - uses: actions/cache@v1\n      - name: Run the part\n",
            &["has a step that is not listed, with the `if` missing: `actions/cache@v1`"],
        );
    }

    #[test]
    fn a_listed_step_has_its_variables_or_inputs_and_no_other() {
        for (old, new, message) in [
            (
                "ref: ${{ github.sha }}",
                "ref: main",
                "has a step whose `ref` is not `${{ github.sha }}`",
            ),
            (
                "          ref: ${{ github.sha }}\n",
                "          ref: ${{ github.sha }}\n          path: elsewhere\n",
                "`with` of a step of job `part` has the key `path`",
            ),
            (
                "CHECK_BASE: ${{ github.event.before }}",
                "CHECK_BASE: ${{ github.sha }}",
                "has a step whose `CHECK_BASE` is not `${{ github.event.before }}`",
            ),
            (
                "          CHECK_BASE:",
                "          RUSTFLAGS: --cap-lints=warn\n          CHECK_BASE:",
                "`env` of a step of job `part` has the key `RUSTFLAGS`",
            ),
            (
                "        if: ${{ always() }}\n        uses:",
                "        if: ${{ success() }}\n        uses:",
                "has a step whose `if` is `${{ success() }}`, not `${{ always() }}`",
            ),
            (
                "          name: check-receipt-${{ matrix.job }}-${{ github.sha }}",
                "          name: check-receipt-${{ matrix.job }}",
                "has a step whose `name` is not `check-receipt-${{ matrix.job }}-${{ github.sha }}`",
            ),
            (
                "actions/upload-artifact@",
                "someone/upload-artifact@",
                "has a step that is not listed",
            ),
        ] {
            let found = split_with(old, new);
            assert!(found[0].contains(message), "{found:?}");
        }
        // The version of an action is not held.
        assert_eq!(
            split_with(
                "checkout@3d3c42e5aac5ba805825da76410c181273ba90b1",
                "checkout@v8"
            ),
            Vec::<String>::new()
        );
    }

    #[test]
    fn a_split_workflow_that_cannot_be_read_is_a_problem() {
        for text in ["", "jobs: [", "on: push\n"] {
            let found = check_split([(PATH, Some(text.as_bytes()))], &sample());
            assert_eq!(found.len(), 1, "{found:?}");
            assert!(found[0].contains("is not a readable workflow"), "{found:?}");
        }
        assert_eq!(check_split([(PATH, None)], &sample()).len(), 1);
    }
}
