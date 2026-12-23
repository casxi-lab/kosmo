//! The tests of the narrowed probe passes. The probe pass of a workspace
//! that `check::PROBE_TEST_TARGETS` lists runs only the integration tests
//! listed there; the workspace's own command has run every test without
//! call probes. No test is lost by this as long as every test that depends
//! on the feature `call-probes` is listed, so in such a workspace:
//!
//! - an integration test whose file names the feature is listed, and every
//!   listed name has such a file;
//! - no file that integration tests bring in names the feature, be it a
//!   listed test itself, nor does any other file under `tests/`, since the
//!   tests that share it would depend on it unseen;
//! - no unit test or doc test names it: neither the items that only builds
//!   of unit tests have, nor the files that they bring in, nor the code of
//!   the doc tests;
//! - no condition that names it leaves out tests when the feature is off:
//!   unit tests, for which `any(test, feature = "call-probes")` holds, or
//!   doc tests, which rustdoc builds without `test`. The conditions are
//!   those of `cfg`, of the arms of `cfg_select!`, and of a `cfg_attr` that
//!   adds a `cfg`, the `path` of a module, or docs.
//!
//! The unit tests and doc tests of a crate are those of every file outside
//! its `tests/`, so also of its examples and of programs outside `src/`.
//!
//! A file names the feature with the tokens `feature = "call-probes"`, in an
//! attribute or in the arguments of a macro as `cfg!`, also under
//! `not(...)`; comments, other strings and variables never match. A
//! condition that names it and cannot be read counts as the feature itself.
//!
//! The check reads names, not what they mean, and expands no macro, so
//! review covers a test that depends on the feature through something else:
//! a macro defined outside test code whose expansion holds the test or its
//! `cfg`, an item outside test code whose value the feature changes, as a
//! constant that holds `cfg!`, or docs that `include_str!` brings in, whose
//! code is an indented block without a fence, or whose fences stand under a
//! condition besides the feature, as that of a platform. The step rejects
//! elsewhere a target whose `required-features` name the feature, and code
//! in a file without the ending `.rs`, which it would not read.

use std::collections::{BTreeMap, BTreeSet};

use proc_macro2::{Delimiter, Group, TokenStream, TokenTree};
use syn::punctuated::Punctuated;

use super::clock::{self, attribute_at, item_end};
use super::source::{self, CfgFeatureExpr, Kind, SourcePath, Tri, is_punct};
use super::{COVERAGE_SOURCE, Index, Problems, integration_test_target, resolve};
use crate::repo::{self, Tree};

/// The feature that turns on the call probes of a crate.
pub(super) const FEATURE: &str = "call-probes";

/// The table of the tests that the narrowed probe passes run.
const LISTED: &str = "check::PROBE_TEST_TARGETS";

/// The first and the last line of a part of a file.
type Lines = (usize, usize);

/// What a Rust file of a workspace holds.
#[derive(Default)]
struct Read {
    /// The lines of its code that name the feature.
    named: Vec<usize>,
    /// The items that only builds of unit tests have.
    tests: Vec<Lines>,
    /// The doc tests.
    doc_tests: Vec<Lines>,
    /// The first lines of the doc tests that name the feature.
    named_in_doc_tests: Vec<usize>,
    /// The first lines of the doc tests that only docs under a `cfg_attr`
    /// make, which a build without the feature may leave out.
    left_out_doc_tests: Vec<usize>,
    /// The items that a build without the feature may leave out.
    gated: Vec<Gated>,
    /// The modules and Rust files that it declares or includes.
    brings_in: Vec<SourcePath>,
}

/// An item, or the body of an arm of `cfg_select!`, under a condition that
/// names the feature.
struct Gated {
    /// The line of the condition.
    line: usize,
    /// The lines of the item with its attributes.
    lines: Lines,
    /// Whether a build of unit tests without the feature may leave it out.
    from_unit_tests: bool,
    /// Whether a build of doc tests without the feature may leave it out.
    from_doc_tests: bool,
}

/// What an attribute, or the condition of an arm of `cfg_select!`, says
/// about the item it stands on.
#[derive(Default)]
struct Reading {
    /// Only builds of unit tests have the item.
    test: bool,
    from_unit_tests: bool,
    from_doc_tests: bool,
}

impl Reading {
    fn of(attribute: &Group) -> Reading {
        let mut reading = Reading::default();
        let first = attribute.stream().into_iter().next();
        let read = matches!(&first, Some(TokenTree::Ident(name))
            if ["test", "cfg", "cfg_attr"].contains(&source::unraw(name).as_str()));
        if read
            && syn::parse2::<syn::Meta>(source::plain(attribute.stream()))
                .and_then(|meta| reading.add(&meta, &CfgFeatureExpr::All(Vec::new())))
                .is_err()
        {
            reading.under(&unread(attribute.stream()));
        }
        reading
    }

    /// Adds what the attribute `meta` says when it stands in a `cfg_attr`
    /// whose condition is `outer`.
    fn add(&mut self, meta: &syn::Meta, outer: &CfgFeatureExpr) -> Result<(), syn::Error> {
        if meta.path().is_ident("test") {
            self.test = true;
        }
        // Without the feature, the module may have the tests of another
        // file. The files are not told apart, so neither may have tests.
        if meta.path().is_ident("path") {
            let changes = |test| {
                outcomes(outer, test)
                    .iter()
                    .any(|(with, without)| with != without)
            };
            self.from_unit_tests |= changes(true);
            self.from_doc_tests |= changes(false);
        }
        let syn::Meta::List(list) = meta else {
            return Ok(());
        };
        let added = list.path.is_ident("cfg_attr");
        if !added && !list.path.is_ident("cfg") {
            return Ok(());
        }
        let arguments =
            list.parse_args_with(Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated)?;
        let mut arguments = arguments.iter();
        let Some(condition) = arguments.next() else {
            return Ok(());
        };
        let condition = CfgFeatureExpr::from_meta(condition)?;
        if added {
            // The attributes that a `cfg_attr` adds follow its condition.
            let inner = CfgFeatureExpr::All(vec![outer.clone(), condition]);
            for attribute in arguments {
                self.add(attribute, &inner)?;
            }
        } else {
            // The item is there, too, where the `cfg` is not added.
            let without = CfgFeatureExpr::Not(Box::new(outer.clone()));
            self.under(&CfgFeatureExpr::Any(vec![without, condition]));
        }
        Ok(())
    }

    /// Adds what `cfg(condition)` says about an item.
    fn under(&mut self, condition: &CfgFeatureExpr) {
        self.test |= condition.eval_with(&|_| Tri::Unknown, Tri::False) == Tri::False;
        self.from_unit_tests |= outcomes(condition, true).contains(&LEFT_OUT);
        self.from_doc_tests |= outcomes(condition, false).contains(&LEFT_OUT);
    }
}

/// The outcome of a condition that holds with the feature and not without.
const LEFT_OUT: (bool, bool) = (true, false);

/// The outcomes that `condition` may have where the predicate `test` is
/// `test`, each as the one with the feature and the one without it when all
/// else is the same. Any other predicate may hold or not, at each place on
/// its own.
fn outcomes(condition: &CfgFeatureExpr, test: bool) -> BTreeSet<(bool, bool)> {
    // Those of `items` joined by `join`, which `empty` leaves as they are.
    let joined = |items: &[CfgFeatureExpr], empty: bool, join: fn(bool, bool) -> bool| {
        items
            .iter()
            .fold(BTreeSet::from([(empty, empty)]), |found, item| {
                let item = outcomes(item, test);
                found
                    .iter()
                    .flat_map(|a| item.iter().map(move |b| (join(a.0, b.0), join(a.1, b.1))))
                    .collect()
            })
    };
    match condition {
        CfgFeatureExpr::Feature(name) if name == FEATURE => BTreeSet::from([LEFT_OUT]),
        CfgFeatureExpr::Feature(_) | CfgFeatureExpr::NonFeature => {
            BTreeSet::from([(true, true), (false, false)])
        }
        CfgFeatureExpr::Test => BTreeSet::from([(test, test)]),
        CfgFeatureExpr::Not(inner) => outcomes(inner, test)
            .into_iter()
            .map(|(with, without)| (!with, !without))
            .collect(),
        CfgFeatureExpr::All(items) => joined(items, true, |a, b| a && b),
        CfgFeatureExpr::Any(items) => joined(items, false, |a, b| a || b),
    }
}

/// What the condition `stream`, which cannot be read, counts as: the
/// feature if it names it.
fn unread(stream: TokenStream) -> CfgFeatureExpr {
    let mut lines = Vec::new();
    named(stream, true, &mut lines);
    if lines.is_empty() {
        CfgFeatureExpr::NonFeature
    } else {
        CfgFeatureExpr::Feature(FEATURE.to_string())
    }
}

/// The condition `stream`, as written in a `cfg`.
fn condition(stream: TokenStream) -> CfgFeatureExpr {
    CfgFeatureExpr::read(stream.clone()).unwrap_or_else(|_| unread(stream))
}

/// The Rust code blocks of the docs in `stream` with or without the
/// feature. Docs under a `cfg_attr` that the feature may turn on are there
/// only with it, those that it may turn off only without, those whose
/// condition never holds not at all, and all others always.
fn doc_blocks(stream: TokenStream, with: bool) -> Vec<Vec<(usize, String)>> {
    let holds = |stream: TokenStream| {
        let outcomes = outcomes(&condition(stream), false);
        if outcomes.contains(&LEFT_OUT) {
            with
        } else if outcomes.contains(&(false, true)) {
            !with
        } else {
            outcomes.contains(&(true, true))
        }
    };
    let mut blocks = Vec::new();
    clock::doc_blocks(stream, &holds, &mut blocks);
    blocks
}

impl Read {
    /// Reads the file with the tokens `stream` and, unless it is a `mod.rs`
    /// file, the name `stem`.
    fn of(stream: TokenStream, stem: Option<&str>) -> Read {
        let mut read = Read::default();
        named(stream.clone(), false, &mut read.named);
        read.items(stream.clone());
        let mut blocks = Vec::new();
        clock::doc_blocks(stream.clone(), &|_| true, &mut blocks);
        for block in blocks {
            let (Some((first, _)), Some((last, _))) = (block.first(), block.last()) else {
                continue;
            };
            read.doc_tests.push((*first, *last));
            let text: Vec<&str> = block.iter().map(|(_, text)| text.as_str()).collect();
            let mut lines = Vec::new();
            if let Ok(tokens) = source::tokens(&text.join("\n")) {
                named(tokens, false, &mut lines);
            }
            if !lines.is_empty() {
                read.named_in_doc_tests.push(*first);
            }
        }
        if !read.named.is_empty() {
            let without = doc_blocks(stream.clone(), false);
            read.left_out_doc_tests = doc_blocks(stream.clone(), true)
                .iter()
                .filter(|block| !without.contains(block))
                .filter_map(|block| block.first())
                .map(|(line, _)| *line)
                .collect();
        }
        read.brings_in = source::code_files(stream, stem);
        read
    }

    /// The test items and the items under a condition in `stream`, at any
    /// depth.
    fn items(&mut self, stream: TokenStream) {
        let trees: Vec<TokenTree> = stream.into_iter().collect();
        let (Some(start), Some(end)) = (trees.first(), trees.last()) else {
            return;
        };
        // What the inner attributes `#![...]` of a file or a module stand on.
        let all = (first_line(start), last_line(end));
        let mut at = 0;
        while at < trees.len() {
            // The outer attributes in front of an item, and where they start.
            let mut start = at;
            let mut outer = Vec::new();
            while let Some((attribute, after)) = attribute_at(&trees, at) {
                if is_punct(trees.get(at + 1), '!') {
                    self.item(attribute, all);
                } else {
                    if outer.is_empty() {
                        start = at;
                    }
                    outer.push(attribute);
                }
                at = after;
            }
            if !outer.is_empty() {
                let end = item_end(&trees, at);
                let lines = (first_line(&trees[start]), last_line(&trees[end]));
                for attribute in outer {
                    self.item(attribute, lines);
                }
            }
            if let Some(TokenTree::Ident(name)) = trees.get(at)
                && source::unraw(name) == "cfg_select"
                && is_punct(trees.get(at + 1), '!')
                && let Some(TokenTree::Group(arms)) = trees.get(at + 2)
            {
                self.arms(arms.stream());
            }
            if let Some(TokenTree::Group(group)) = trees.get(at) {
                self.items(group.stream());
            }
            at += 1;
        }
    }

    /// The arms `condition => body` of a `cfg_select!`, which becomes the
    /// body of the first one whose condition holds; `_` always does.
    fn arms(&mut self, stream: TokenStream) {
        let trees: Vec<TokenTree> = stream.into_iter().collect();
        // The conditions of the arms before, each under `not`.
        let mut others = Vec::new();
        let mut at = 0;
        while at < trees.len() {
            let arrow = (at..trees.len()).find(|arrow| {
                is_punct(trees.get(*arrow), '=') && is_punct(trees.get(arrow + 1), '>')
            });
            let Some((arrow, body)) = arrow.and_then(|at| Some((at, trees.get(at + 2)?))) else {
                return;
            };
            // A body without braces ends with a comma.
            let braces =
                matches!(body, TokenTree::Group(group) if group.delimiter() == Delimiter::Brace);
            let end = (arrow + 2..trees.len())
                .find(|end| braces || is_punct(trees.get(end + 1), ','))
                .unwrap_or(trees.len() - 1);
            let stream: TokenStream = trees[at..arrow].iter().cloned().collect();
            let mut arm = others.clone();
            if stream.to_string() != "_" {
                let condition = condition(stream);
                others.push(CfgFeatureExpr::Not(Box::new(condition.clone())));
                arm.push(condition);
            }
            let mut reading = Reading::default();
            reading.under(&CfgFeatureExpr::All(arm));
            let lines = (first_line(body), last_line(&trees[end]));
            self.record(&reading, first_line(&trees[at]), lines);
            at = end + 1 + usize::from(is_punct(trees.get(end + 1), ','));
        }
    }

    /// An item on `lines` with `attribute` among its attributes.
    fn item(&mut self, attribute: &Group, lines: Lines) {
        let line = attribute.span().start().line;
        self.record(&Reading::of(attribute), line, lines);
    }

    /// An item on `lines` of which a condition on `line` says `reading`.
    fn record(&mut self, reading: &Reading, line: usize, lines: Lines) {
        if reading.test {
            self.tests.push(lines);
        }
        if reading.from_unit_tests || reading.from_doc_tests {
            self.gated.push(Gated {
                line,
                lines,
                from_unit_tests: reading.from_unit_tests,
                from_doc_tests: reading.from_doc_tests,
            });
        }
    }

    fn in_test(&self, line: usize) -> bool {
        self.tests.iter().any(|tests| contains(*tests, line))
    }

    fn unit_tests(&self) -> &[Lines] {
        &self.tests
    }

    fn doc_tests(&self) -> &[Lines] {
        &self.doc_tests
    }
}

fn first_line(tree: &TokenTree) -> usize {
    tree.span().start().line
}

fn last_line(tree: &TokenTree) -> usize {
    tree.span().end().line
}

fn contains((first, last): Lines, line: usize) -> bool {
    (first..=last).contains(&line)
}

/// The lines in `stream`, at any depth, that name the feature in an
/// attribute or in the arguments of a macro; `inside` says whether `stream`
/// lies in one.
fn named(stream: TokenStream, inside: bool, found: &mut Vec<usize>) {
    let trees: Vec<TokenTree> = stream.into_iter().collect();
    for (at, tree) in trees.iter().enumerate() {
        let before = |back| at.checked_sub(back).and_then(|at| trees.get(at));
        match tree {
            TokenTree::Group(group) => {
                let begins = is_punct(before(1), '#') || is_punct(before(1), '!');
                named(group.stream(), inside || begins, found);
            }
            TokenTree::Literal(literal)
                if inside
                    && matches!(before(2), Some(TokenTree::Ident(key)) if source::unraw(key) == "feature")
                    && is_punct(before(1), '=')
                    && source::string(literal).as_deref() == Some(FEATURE) =>
            {
                found.push(first_line(tree));
            }
            _ => {}
        }
    }
}

/// The Rust files of a workspace by path.
struct Files<'a> {
    reads: BTreeMap<&'a str, Read>,
    /// The files that each file brings in, with the line that does.
    brought: BTreeMap<&'a str, Vec<(usize, &'a str)>>,
}

impl<'a> Files<'a> {
    /// Reads the files under the directory `workspace`, of which
    /// `is_target` finds the integration tests. A file whose tokens cannot
    /// be read is reported by the repository boundary instead.
    fn read(tree: &'a Tree, workspace: &str, is_target: impl Fn(&str) -> bool) -> Files<'a> {
        let reads: BTreeMap<&str, Read> = tree
            .texts()
            .filter(|(path, _)| super::is_rust_under(path, workspace))
            .filter_map(|(path, text)| {
                let stream = source::tokens(text).ok()?;
                Some((path, Read::of(stream, super::stem(path))))
            })
            .collect();
        let candidates = |path: &str, file: &SourcePath| -> Vec<&'a str> {
            file.candidates
                .iter()
                .filter_map(|file| resolve(tree, repo::parent(path), file).ok())
                .filter_map(|file| reads.get_key_value(file.as_str()).map(|(path, _)| *path))
                .collect()
        };
        let brought_as = |kind: Kind| -> BTreeSet<&str> {
            reads
                .iter()
                .flat_map(|(&path, read)| read.brings_in.iter().map(move |file| (path, file)))
                .filter(|(_, file)| file.kind == kind)
                .flat_map(|(path, file)| candidates(path, file))
                .collect()
        };
        let (modules, named) = (brought_as(Kind::Module), brought_as(Kind::Code));
        let brought: BTreeMap<&str, Vec<(usize, &str)>> = reads
            .iter()
            .map(|(&path, read)| {
                // The modules of a module file lie in the directory of its
                // name, those of a crate root or of a file that a `#[path]`
                // or an `include!` names next to it.
                let own = super::stem(path)
                    .filter(|_| modules.contains(path) && !named.contains(path) && !is_target(path))
                    .map(|stem| format!("{}/{stem}", repo::parent(path)));
                let files = read.brings_in.iter().flat_map(|file| {
                    let mut found = candidates(path, file);
                    if let Some(own) = own.as_deref().filter(|_| file.kind == Kind::Module)
                        && found.iter().any(|path| repo::is_within(path, own))
                    {
                        found.retain(|path| repo::is_within(path, own));
                    }
                    found.into_iter().map(move |path| (file.line, path))
                });
                (path, files.collect())
            })
            .collect();
        Files { reads, brought }
    }

    /// The files that the lines `within` of the file `path`, or all of it,
    /// bring in, with those that they bring in in turn.
    fn brought_in(&self, path: &'a str, within: Option<Lines>) -> BTreeSet<&'a str> {
        let mut found = BTreeSet::new();
        let mut work = vec![(path, within)];
        while let Some((path, within)) = work.pop() {
            for (line, file) in self.brought.get(path).into_iter().flatten() {
                if within.is_none_or(|lines| contains(lines, *line)) && found.insert(*file) {
                    work.push((*file, None));
                }
            }
        }
        found
    }
}

/// The tests of the workspaces that `tables` lists as
/// `(workspace, integration tests)`, as `check::PROBE_TEST_TARGETS` does;
/// `passes` are the probe passes, as `(workspace, features)`.
pub(super) fn check(
    tree: &Tree,
    index: &Index,
    passes: &[(&str, &str)],
    tables: &[(&str, &[&str])],
    problems: &mut Problems,
) {
    let crates: Vec<&str> = index
        .places()
        .map(|place| place.krate.path.as_str())
        .collect();
    for (workspace, listed) in tables {
        if !passes.iter().any(|(pass, _)| pass == workspace) {
            problems.insert(format!(
                "{COVERAGE_SOURCE}: PROBE_TEST_TARGETS lists tests for {workspace}, for which PROBE_PASSES has no pass"
            ));
            continue;
        }
        let found = check_workspace(tree, workspace, &crates, listed, problems);
        for test in listed.iter().filter(|test| !found.contains(**test)) {
            problems.insert(format!(
                "{COVERAGE_SOURCE}: PROBE_TEST_TARGETS lists {test} for {workspace}, where no integration test of that name depends on {FEATURE}"
            ));
        }
    }
}

/// Checks the tests of the workspace in the directory `workspace`, whose
/// crates are among those in the directories `crates`, and returns the
/// integration tests whose files name the feature.
fn check_workspace<'a>(
    tree: &'a Tree,
    workspace: &str,
    crates: &[&str],
    listed: &[&str],
    problems: &mut Problems,
) -> BTreeSet<&'a str> {
    let mut found = BTreeSet::new();
    let target = |path: &'a str| {
        crates
            .iter()
            .find_map(|dir| integration_test_target(path, &format!("{dir}/tests/")))
    };
    let in_tests = |path: &str| {
        crates
            .iter()
            .any(|dir| repo::is_within(path, &format!("{dir}/tests")))
    };
    let files = Files::read(tree, workspace, |path| {
        crates
            .iter()
            .any(|dir| integration_test_target(path, &format!("{dir}/tests/")).is_some())
    });
    // The files that integration tests bring in, the files outside `tests/`
    // with those that they bring in, and the files that their unit tests
    // bring in.
    let mut shared = BTreeSet::new();
    let mut code = BTreeSet::new();
    for &path in files.reads.keys() {
        if in_tests(path) {
            shared.extend(files.brought_in(path, None));
        } else {
            code.insert(path);
            code.extend(files.brought_in(path, None));
        }
    }
    let mut unit = BTreeSet::new();
    for &path in &code {
        for lines in &files.reads[path].tests {
            unit.extend(files.brought_in(path, Some(*lines)));
        }
    }
    let only = format!(
        "the probe pass of {workspace} runs only the integration tests that {LISTED} lists"
    );
    for (&path, read) in &files.reads {
        if let Some(line) = read.named.first() {
            let test = target(path);
            let is_listed = test.is_some_and(|test| listed.contains(&test));
            found.extend(test);
            if shared.contains(path) || (test.is_none() && in_tests(path)) {
                problems.insert(format!(
                    "{path}:{line}: depends on {FEATURE} in a file that integration tests share; only the file of a test may, so that {LISTED} can list the test"
                ));
            } else if let Some(test) = test.filter(|_| !is_listed) {
                problems.insert(format!(
                    "{path}:{line}: the integration test {test} depends on {FEATURE}, but {LISTED} does not list it for {workspace}, so no step runs it with probes"
                ));
            }
        }
        if !code.contains(path) {
            continue;
        }
        let in_test = |line: usize| unit.contains(path) || read.in_test(line);
        let in_code = read.named.iter().filter(|line| in_test(**line));
        for line in in_code.chain(&read.named_in_doc_tests) {
            problems.insert(format!(
                "{path}:{line}: a unit test or a doc test depends on {FEATURE}; {only}"
            ));
        }
        let gated = read.gated.iter().filter(|gated| {
            let brought = files.brought_in(path, Some(gated.lines));
            let hold = |tests: fn(&Read) -> &[Lines]| {
                tests(read)
                    .iter()
                    .any(|(first, _)| contains(gated.lines, *first))
                    || brought
                        .iter()
                        .any(|file| !tests(&files.reads[file]).is_empty())
            };
            (gated.from_unit_tests && hold(Read::unit_tests))
                || (gated.from_doc_tests && hold(Read::doc_tests))
        });
        let left_out = gated
            .map(|gated| &gated.line)
            .chain(&read.left_out_doc_tests);
        for line in left_out.filter(|line| !in_test(**line)) {
            problems.insert(format!(
                "{path}:{line}: leaves tests out of builds without {FEATURE}; {only}"
            ));
        }
    }
    found
}
