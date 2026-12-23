//! The tests of the narrowed probe passes. The probe pass of a workspace
//! that `check::PROBE_TEST_TARGETS` lists runs only the integration tests
//! listed there; the workspace's own command has run every test without
//! call probes. No test is lost by this as long as every test that depends
//! on the feature `call-probes` is listed, so in such a workspace:
//!
//! - an integration test whose file names the feature is listed, and every
//!   listed name has such a file;
//! - no other file under `tests/` names the feature, since the tests that
//!   share it would depend on it unseen;
//! - no test code under `src/` names it: neither the items that only builds
//!   of unit tests have, nor the files that they or the integration tests
//!   bring in, nor the doc tests;
//! - no `cfg` attribute under `src/` that names it leaves out tests when the
//!   feature is off: unit tests, for which `any(test, feature =
//!   "call-probes")` holds, or doc tests, which rustdoc builds without
//!   `test`.
//!
//! A file names the feature with the tokens `feature = "call-probes"`, in an
//! attribute or in `cfg!`, also under `not(...)`; comments and other strings
//! never match.
//!
//! The check reads names, not what they mean, so review covers a test that
//! depends on the feature through something else: a macro defined outside
//! test code that puts the `cfg` on a test, or an item outside test code
//! whose value the feature changes, as a constant that holds `cfg!`.

use std::collections::{BTreeMap, BTreeSet};

use proc_macro2::{Group, TokenStream, TokenTree};
use syn::punctuated::Punctuated;

use super::clock::{self, attribute_at, item_end};
use super::source::{self, CfgFeatureExpr, SourcePath, Tri, is_punct};
use super::{COVERAGE_SOURCE, Index, Problems, integration_test_target, resolve};
use crate::repo::{self, Tree};

/// The feature that turns on the call probes of a crate.
pub(super) const FEATURE: &str = "call-probes";

/// The table of the tests that the narrowed probe passes run.
const LISTED: &str = "check::PROBE_TEST_TARGETS";

/// The first and the last line of a part of a file.
type Lines = (usize, usize);

/// What a Rust file of a crate holds.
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
    /// The items that a build without the feature may leave out.
    gated: Vec<Gated>,
    /// The modules and Rust files that it declares or includes.
    brings_in: Vec<SourcePath>,
}

/// An item under a `cfg` that names the feature.
struct Gated {
    /// The line of the attribute.
    line: usize,
    /// The lines of the item with its attributes.
    lines: Lines,
    /// Whether a build of unit tests without the feature may leave it out.
    from_unit_tests: bool,
    /// Whether a build of doc tests without the feature may leave it out.
    from_doc_tests: bool,
}

/// What an attribute says about the item it stands on.
#[derive(Default)]
struct Reading {
    /// Only builds of unit tests have the item.
    test: bool,
    from_unit_tests: bool,
    from_doc_tests: bool,
}

impl Reading {
    fn of(attribute: &Group) -> Reading {
        let first = attribute.stream().into_iter().next();
        let read = matches!(&first, Some(TokenTree::Ident(name))
            if ["test", "cfg", "cfg_attr"].contains(&source::unraw(name).as_str()));
        if !read {
            return Reading::default();
        }
        let Ok(meta) = syn::parse2::<syn::Meta>(attribute.stream()) else {
            return Reading::default();
        };
        if meta.path().is_ident("test") {
            return Reading {
                test: true,
                ..Reading::default()
            };
        }
        let syn::Meta::List(list) = &meta else {
            return Reading::default();
        };
        let arguments = list
            .parse_args_with(Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated)
            .unwrap_or_default();
        let mut arguments = arguments.iter();
        let Some(Ok(condition)) = arguments.next().map(CfgFeatureExpr::from_meta) else {
            return Reading::default();
        };
        if list.path.is_ident("cfg") {
            return Reading::under(&condition);
        }
        // The attributes that a `cfg_attr` adds follow its condition; a
        // `cfg` among them holds, too, where the condition does not.
        let mut reading = Reading::default();
        for added in arguments {
            if added.path().is_ident("test") {
                reading.test = true;
            }
            if added.path().is_ident("cfg")
                && let syn::Meta::List(list) = added
                && let Ok(inner) = list.parse_args::<syn::Meta>()
                && let Ok(inner) = CfgFeatureExpr::from_meta(&inner)
            {
                let without = CfgFeatureExpr::Not(Box::new(condition.clone()));
                let added = Reading::under(&CfgFeatureExpr::Any(vec![without, inner]));
                reading.test |= added.test;
                reading.from_unit_tests |= added.from_unit_tests;
                reading.from_doc_tests |= added.from_doc_tests;
            }
        }
        reading
    }

    /// What `cfg(condition)` says about an item.
    fn under(condition: &CfgFeatureExpr) -> Reading {
        let mut names = BTreeSet::new();
        condition.collect_features(&mut names);
        let without_probes = |name: &str| {
            if name == FEATURE {
                Tri::False
            } else {
                Tri::Unknown
            }
        };
        let left_out = |test| {
            names.contains(FEATURE) && condition.eval_with(&without_probes, test) != Tri::True
        };
        Reading {
            test: condition.eval_with(&|_| Tri::Unknown, Tri::False) == Tri::False,
            from_unit_tests: left_out(Tri::True),
            from_doc_tests: left_out(Tri::False),
        }
    }
}

impl Read {
    /// Reads the file with the tokens `stream` and, unless it is a `mod.rs`
    /// file, the name `stem`.
    fn of(stream: TokenStream, stem: Option<&str>) -> Read {
        let mut read = Read::default();
        named(stream.clone(), &mut read.named);
        read.items(stream.clone());
        let mut blocks = Vec::new();
        clock::doc_blocks(stream.clone(), &mut blocks);
        for block in blocks {
            let (Some((first, _)), Some((last, _))) = (block.first(), block.last()) else {
                continue;
            };
            read.doc_tests.push((*first, *last));
            let text: Vec<&str> = block.iter().map(|(_, text)| text.as_str()).collect();
            let mut lines = Vec::new();
            if let Ok(tokens) = source::tokens(&text.join("\n")) {
                named(tokens, &mut lines);
            }
            if !lines.is_empty() {
                read.named_in_doc_tests.push(*first);
            }
        }
        read.brings_in = source::code_files(stream, stem);
        read
    }

    /// The test items and the items under a `cfg` in `stream`, at any depth.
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
                    start = after;
                } else {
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
            if let Some(TokenTree::Group(group)) = trees.get(at) {
                self.items(group.stream());
            }
            at += 1;
        }
    }

    /// An item on `lines` with `attribute` among its attributes.
    fn item(&mut self, attribute: &Group, lines: Lines) {
        let reading = Reading::of(attribute);
        if reading.test {
            self.tests.push(lines);
        }
        if reading.from_unit_tests || reading.from_doc_tests {
            self.gated.push(Gated {
                line: attribute.span().start().line,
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

/// The lines in `stream`, at any depth, that name the feature.
fn named(stream: TokenStream, found: &mut Vec<usize>) {
    let trees: Vec<TokenTree> = stream.into_iter().collect();
    for (at, tree) in trees.iter().enumerate() {
        match tree {
            TokenTree::Group(group) => named(group.stream(), found),
            TokenTree::Literal(literal) => {
                let key = at.checked_sub(2).and_then(|key| trees.get(key));
                if matches!(key, Some(TokenTree::Ident(key)) if source::unraw(key) == "feature")
                    && is_punct(trees.get(at - 1), '=')
                    && source::string(literal).as_deref() == Some(FEATURE)
                {
                    found.push(first_line(tree));
                }
            }
            _ => {}
        }
    }
}

/// The files of `reads` that the lines `within` of the file `path`, or all
/// of it, bring in, with those that they bring in in turn.
fn brought_in<'a>(
    tree: &Tree,
    reads: &BTreeMap<&'a str, Read>,
    path: &'a str,
    within: Option<Lines>,
) -> BTreeSet<&'a str> {
    let mut found = BTreeSet::new();
    let mut work = vec![(path, within)];
    while let Some((path, within)) = work.pop() {
        let Some(read) = reads.get(path) else {
            continue;
        };
        for file in &read.brings_in {
            if within.is_some_and(|lines| !contains(lines, file.line)) {
                continue;
            }
            for candidate in &file.candidates {
                if let Ok(target) = resolve(tree, repo::parent(path), candidate)
                    && let Some((target, _)) = reads.get_key_value(target.as_str())
                    && found.insert(*target)
                {
                    work.push((*target, None));
                }
            }
        }
    }
    found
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
    for (workspace, listed) in tables {
        if !passes.iter().any(|(pass, _)| pass == workspace) {
            problems.insert(format!(
                "{COVERAGE_SOURCE}: PROBE_TEST_TARGETS lists tests for {workspace}, for which PROBE_PASSES has no pass"
            ));
            continue;
        }
        let mut found = BTreeSet::new();
        for place in index.places() {
            if index.workspaces[place.workspace].1.path == *workspace {
                let dir = place.krate.path.as_str();
                check_crate(tree, workspace, dir, listed, &mut found, problems);
            }
        }
        for test in listed.iter().filter(|test| !found.contains(**test)) {
            problems.insert(format!(
                "{COVERAGE_SOURCE}: PROBE_TEST_TARGETS lists {test} for {workspace}, where no integration test of that name depends on {FEATURE}"
            ));
        }
    }
}

/// The tests of the crate in `dir`; those of `listed` whose files name the
/// feature are added to `found`. A file whose tokens cannot be read is
/// reported by the repository boundary instead.
fn check_crate<'a>(
    tree: &'a Tree,
    workspace: &str,
    dir: &str,
    listed: &[&str],
    found: &mut BTreeSet<&'a str>,
    problems: &mut Problems,
) {
    let files: Vec<(&str, &str)> = tree
        .texts()
        .filter(|(path, _)| super::is_rust_under(path, dir))
        .collect();
    if !files.iter().any(|(_, text)| text.contains(FEATURE)) {
        return;
    }
    let reads: BTreeMap<&str, Read> = files
        .into_iter()
        .filter_map(|(path, text)| {
            let stream = source::tokens(text).ok()?;
            Some((path, Read::of(stream, super::stem(path))))
        })
        .collect();
    let (src, tests) = (format!("{dir}/src"), format!("{dir}/tests/"));
    let only = format!(
        "the probe pass of {workspace} runs only the integration tests that {LISTED} lists"
    );
    // The files that test code brings in are test code.
    let mut test_files = BTreeSet::new();
    for (&path, read) in &reads {
        if path.starts_with(&tests) {
            test_files.extend(brought_in(tree, &reads, path, None));
            let Some(line) = read.named.first() else {
                continue;
            };
            match integration_test_target(path, &tests) {
                Some(test) if listed.contains(&test) => {
                    found.insert(test);
                }
                Some(test) => {
                    problems.insert(format!(
                        "{path}:{line}: the integration test {test} depends on {FEATURE}, but {LISTED} does not list it for {workspace}, so no step runs it with probes"
                    ));
                }
                None => {
                    problems.insert(format!(
                        "{path}:{line}: depends on {FEATURE} in a file that integration tests share; only the file of a test may, so that {LISTED} can list the test"
                    ));
                }
            }
        } else if repo::is_within(path, &src) {
            for lines in &read.tests {
                test_files.extend(brought_in(tree, &reads, path, Some(*lines)));
            }
        }
    }
    for (&path, read) in &reads {
        if !repo::is_within(path, &src) {
            continue;
        }
        let in_test = |line: usize| test_files.contains(path) || read.in_test(line);
        let in_code = read.named.iter().filter(|line| in_test(**line));
        for line in in_code.chain(&read.named_in_doc_tests) {
            problems.insert(format!(
                "{path}:{line}: test code under src/ depends on {FEATURE}; {only}"
            ));
        }
        for gated in read.gated.iter().filter(|gated| !in_test(gated.line)) {
            let files = brought_in(tree, &reads, path, Some(gated.lines));
            let holds = |tests: fn(&Read) -> &[Lines]| {
                tests(read)
                    .iter()
                    .any(|(first, _)| contains(gated.lines, *first))
                    || files
                        .iter()
                        .filter_map(|file| reads.get(file))
                        .any(|read| !tests(read).is_empty())
            };
            if (gated.from_unit_tests && holds(Read::unit_tests))
                || (gated.from_doc_tests && holds(Read::doc_tests))
            {
                problems.insert(format!(
                    "{path}:{}: leaves tests out of builds without {FEATURE}; {only}",
                    gated.line
                ));
            }
        }
    }
}
