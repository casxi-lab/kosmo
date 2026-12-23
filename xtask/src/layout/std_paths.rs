//! The standard library on the device: the crates that run on the device
//! write only the paths of `std` that the table `xtask/std-paths.toml`
//! lists for them, and nothing of what runs only on the host.
//!
//! Every crate of the layout table runs on the device unless the table
//! marks it `host-only`, and so does every module of such a crate unless
//! `host-only-modules` names it. [`HOST_ONLY`] fixes the marks. The rule
//! reads the Rust files under `src/` of these crates, without the marked
//! modules, without the items whose `cfg` condition fails when `test` and
//! every feature are off, and without the files that only those bring in.
//! What remains is device code: it compiles in a build of the crate alone,
//! perhaps only for some targets.
//!
//! In device code the scan of the platform boundary finds the paths that
//! start with `std`, so imports, renames, nested `use` trees and the bodies
//! of macro calls are followed. A path counts up to its first segment that
//! starts with an upper-case letter, a type, a trait or a constant, and a
//! macro with its `!`. The import of a module counts only when the crate
//! writes no longer path through it, and that of a macro only when the crate
//! does not call it.

use std::collections::{BTreeMap, BTreeSet};

use proc_macro2::{Delimiter, Group, TokenStream, TokenTree};
use serde::Deserialize;
use toml::Spanned;

use super::clock::{attribute_at, item_end, item_lines};
use super::platform::{self, Finder, Use};
use super::source::{self, CfgFeatureExpr, Tri, is_punct, unraw};
use super::{Edge, Index, Place, Problems, TABLE as LAYOUT};
use crate::repo::{self, Tree};

/// The table of the paths of `std` that device code writes.
pub const TABLE: &str = "xtask/std-paths.toml";

/// The crate of the call probes. Crates depend on it only through their
/// feature `call-probes`, which the rule on call probes checks.
const TESTKIT: &str = "kosmo-testkit";

/// The condition of the marked modules: the platforms that kosmo is
/// developed and tested on.
const HOST: &str = "any(target_os = \"linux\", target_os = \"macos\")";

/// The crates and modules that run only on the host. The layout table
/// marks them, and the marks agree with this list: a mark takes code out of
/// the rule, so adding one changes the rule.
#[derive(Debug, Clone, Copy)]
pub struct HostOnly<'a> {
    /// The crates.
    pub crates: &'a [&'a str],
    /// The modules in the library root of other crates.
    pub modules: &'a [(&'a str, &'a [&'a str])],
}

/// The marks of this repository: the conformance tests of the protocol, the
/// display servers that run in a host process, the test support and the
/// program, which is a front end in a host terminal; and the transport and
/// the job backend that use sockets and threads of the host, with the
/// in-process transport and the conformance suite that only tests use.
pub const HOST_ONLY: HostOnly = HostOnly {
    crates: &[
        "kosmo",
        "kosmo-proto-conformance",
        "kosmo-server-headless",
        "kosmo-server-host",
        TESTKIT,
    ],
    modules: &[
        (
            "kosmo-client",
            &["channel", "conformance", "host", "host_sys"],
        ),
        ("kosmo-jobs", &["stub"]),
    ],
};

impl HostOnly<'_> {
    fn modules_of(&self, name: &str) -> &[&str] {
        self.modules
            .iter()
            .find(|(krate, _)| *krate == name)
            .map_or(&[], |(_, modules)| *modules)
    }
}

/// The table as written.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Rows {
    #[serde(default)]
    paths: Vec<Row>,
}

/// One path of `std`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Row {
    /// The path, from `std`.
    path: Spanned<String>,
    /// The crates whose device code writes it.
    crates: Vec<String>,
    /// What these crates use it for.
    purpose: String,
    /// What carries it on the device.
    device: String,
}

fn read(tree: &Tree) -> Result<(&str, Rows), String> {
    let Some(text) = tree.text(TABLE) else {
        return Err(format!(
            "{TABLE}: missing or not a UTF-8 regular file; the layout step reads it"
        ));
    };
    toml::from_str(text)
        .map(|rows| (text, rows))
        .map_err(|error| match error.span() {
            Some(span) => format!(
                "{TABLE}:{}: {}",
                super::line_of(text, span.start),
                error.message()
            ),
            None => format!("{TABLE}: {}", error.message()),
        })
}

/// The number of paths in the table, if it parses.
pub fn count(tree: &Tree) -> Option<usize> {
    read(tree).ok().map(|(_, rows)| rows.paths.len())
}

/// The first use of a path in the device code of a crate.
#[derive(Debug, Clone, PartialEq, Eq)]
struct FirstUse {
    file: String,
    line: usize,
}

/// The paths of `std` that the device code of each crate writes, as the
/// table writes them.
type Written<'a> = BTreeMap<&'a str, BTreeMap<String, FirstUse>>;

/// The marks of the layout table, the device code of every crate, the
/// dependencies `edges` of the device crates and the table. `host_only` are
/// the marks that the layout table has.
pub fn check(
    tree: &Tree,
    index: &Index,
    edges: &[Edge],
    host_only: &HostOnly,
    problems: &mut Problems,
) {
    check_marks(index, host_only, problems);
    check_dependencies(index, edges, problems);
    let marked = Marked::read(tree, index);
    let mut written = Written::new();
    for place in index.places().filter(|place| !place.krate.host_only) {
        let device = device_code(tree, place, problems);
        check_platform(place, &device.files, problems);
        marked.check(place.name, &device, problems);
        written.insert(place.name, std_paths(&device.files, problems));
    }
    match read(tree) {
        Ok((text, rows)) => check_table(index, text, &rows, &written, problems),
        Err(problem) => {
            problems.insert(problem);
        }
    }
}

/// The marks of the crates in the layout table are those of `host_only`.
fn check_marks(index: &Index, host_only: &HostOnly, problems: &mut Problems) {
    for place in index.places() {
        let (name, krate) = (place.name, place.krate);
        let at = format!("{LAYOUT}: crates.{name}");
        if krate.host_only != host_only.crates.contains(&name) {
            let rule = if krate.host_only { "" } else { "not " };
            problems.insert(format!(
                "{at}: is {rule}marked host-only, against HOST_ONLY in xtask/src/layout/std_paths.rs, which fixes what runs only on the host"
            ));
        }
        let listed: Vec<&str> = krate.host_only_modules.iter().map(String::as_str).collect();
        if listed != host_only.modules_of(name) {
            problems.insert(format!(
                "{at}: host-only-modules lists [{}], against HOST_ONLY in xtask/src/layout/std_paths.rs, which fixes [{}]",
                listed.join(", "),
                host_only.modules_of(name).join(", ")
            ));
        }
        if krate.host_only && !listed.is_empty() {
            problems.insert(format!(
                "{at}: a host-only crate lists no host-only-modules; all of it runs only on the host"
            ));
        }
    }
}

/// No crate that runs on the device depends on a host-only crate, except
/// for its tests and, through call probes, on the test support.
fn check_dependencies(index: &Index, edges: &[Edge], problems: &mut Problems) {
    let host_only = |name: &str| index.place(name).is_some_and(|place| place.krate.host_only);
    for edge in edges {
        if !edge.dev && edge.to != TESTKIT && host_only(edge.to) && !host_only(edge.from) {
            problems.insert(format!(
                "{}: {} {}: is host-only; a crate that runs on the device depends on it only for its tests",
                edge.manifest, edge.kind, edge.to
            ));
        }
    }
}

/// Whether an inner attribute, `#![...]`, starts at `at`.
fn is_inner(trees: &[TokenTree], at: usize) -> bool {
    is_punct(trees.get(at), '#') && is_punct(trees.get(at + 1), '!')
}

/// The attributes that start at `at` and the index after them.
fn attributes(trees: &[TokenTree], mut at: usize) -> (Vec<&Group>, usize) {
    let mut found = Vec::new();
    while let Some((attribute, after)) = attribute_at(trees, at) {
        found.push(attribute);
        at = after;
    }
    (found, at)
}

/// The condition of the attribute `attribute` when it is a `cfg`.
fn condition(attribute: &Group) -> Option<TokenStream> {
    let inner: Vec<TokenTree> = attribute.stream().into_iter().collect();
    match inner.as_slice() {
        [TokenTree::Ident(cfg), TokenTree::Group(condition)]
            if unraw(cfg) == "cfg" && condition.delimiter() == Delimiter::Parenthesis =>
        {
            Some(condition.stream())
        }
        _ => None,
    }
}

/// Whether what `attribute` stands on never compiles when `test` and every
/// feature are off. A condition that cannot be read may hold.
fn is_off(attribute: &Group) -> bool {
    let inner: Vec<TokenTree> = attribute.stream().into_iter().collect();
    if let [TokenTree::Ident(name)] = inner.as_slice() {
        return ["test", "bench"].contains(&unraw(name).as_str());
    }
    condition(attribute)
        .and_then(|condition| CfgFeatureExpr::read(condition).ok())
        .is_some_and(|condition| condition.eval_with(&|_| Tri::False, Tri::False) == Tri::False)
}

/// Whether `attribute` is the `cfg` of the condition [`HOST`].
fn is_host(attribute: &Group) -> bool {
    condition(attribute).is_some_and(|condition| {
        source::tokens(HOST).is_ok_and(|host| host.to_string() == condition.to_string())
    })
}

/// `stream` without every item, field, arm and statement on which an
/// attribute of `left_out` stands, at any depth. An inner attribute, as
/// `#![cfg(test)]`, stands on all of the file, module or block it is in.
fn without(stream: TokenStream, left_out: fn(&Group) -> bool) -> TokenStream {
    let trees: Vec<TokenTree> = stream.into_iter().collect();
    let mut kept = Vec::with_capacity(trees.len());
    let mut at = 0;
    while at < trees.len() {
        if is_inner(&trees, at)
            && let Some((attribute, after)) = attribute_at(&trees, at)
        {
            if left_out(attribute) {
                return TokenStream::new();
            }
            kept.extend_from_slice(&trees[at..after]);
            at = after;
            continue;
        }
        let (found, after) = attributes(&trees, at);
        if found.iter().any(|attribute| left_out(attribute)) {
            at = item_end(&trees, after) + 1;
            continue;
        }
        kept.extend_from_slice(&trees[at..after]);
        at = after;
        match trees.get(at) {
            Some(TokenTree::Group(group)) => {
                let mut inner = Group::new(group.delimiter(), without(group.stream(), left_out));
                inner.set_span(group.span());
                kept.push(TokenTree::Group(inner));
            }
            Some(tree) => kept.push(tree.clone()),
            None => {}
        }
        at += 1;
    }
    kept.into_iter().collect()
}

/// A declaration `mod name;` or `mod name { ... }` in a file, outside its
/// other items.
struct Declared<'a> {
    attributes: Vec<&'a Group>,
    /// From its first attribute to its end.
    tokens: std::ops::RangeInclusive<usize>,
    line: usize,
}

/// The declarations of the module `name` among the items `trees`.
fn declarations<'a>(trees: &'a [TokenTree], name: &str) -> Vec<Declared<'a>> {
    let mut found = Vec::new();
    let mut at = 0;
    while at < trees.len() {
        // An inner attribute stands on the file.
        if is_inner(trees, at)
            && let Some((_, after)) = attribute_at(trees, at)
        {
            at = after;
            continue;
        }
        let start = at;
        let (attributes, mut keyword) = attributes(trees, at);
        if matches!(trees.get(keyword), Some(TokenTree::Ident(word)) if word == "pub") {
            keyword += 1;
            if matches!(trees.get(keyword), Some(TokenTree::Group(group)) if group.delimiter() == Delimiter::Parenthesis)
            {
                keyword += 1;
            }
        }
        if let (Some(TokenTree::Ident(word)), Some(TokenTree::Ident(module))) =
            (trees.get(keyword), trees.get(keyword + 1))
            && word == "mod"
            && unraw(module) == name
        {
            let end = item_end(trees, start);
            found.push(Declared {
                attributes,
                tokens: start..=end,
                line: word.span().start().line,
            });
            at = end + 1;
            continue;
        }
        at = keyword.max(start + 1);
    }
    found
}

fn library_root(place: Place) -> String {
    format!("{}/src/lib.rs", place.krate.path)
}

/// The device code of a crate.
struct Device {
    /// Its files, with their tokens.
    files: BTreeMap<String, TokenStream>,
    /// Those that only items under the condition [`HOST`] bring in: all of
    /// each compiles only under it.
    host: BTreeSet<String>,
}

/// The device code of the crate `place`: its files, without what never
/// compiles when `test` and every feature are off and without the marked
/// modules, each of which its library root declares under the condition
/// [`HOST`]. A file counts unless only what is left out brings it in. A
/// file whose tokens cannot be read is reported by the repository boundary
/// instead.
fn device_code(tree: &Tree, place: Place, problems: &mut Problems) -> Device {
    let src = format!("{}/src", place.krate.path);
    let root = library_root(place);
    let mut kept: BTreeMap<String, TokenStream> = BTreeMap::new();
    // The files that each file brings in: as written, in device code, and in
    // device code outside the condition of the host.
    let mut all: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut device: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut outside: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (path, text) in tree
        .texts()
        .filter(|(path, _)| super::is_rust_under(path, &src))
    {
        let Ok(stream) = source::tokens(text) else {
            continue;
        };
        let brings_in = |stream: &TokenStream| -> BTreeSet<String> {
            source::code_files(stream.clone(), super::stem(path))
                .iter()
                .flat_map(|found| &found.candidates)
                .filter_map(|candidate| super::resolve(tree, repo::parent(path), candidate).ok())
                .filter(|target| target != path && tree.exists(target))
                .collect()
        };
        all.insert(path.to_string(), brings_in(&stream));
        let mut stream = without(stream, is_off);
        if path == root {
            stream = without_marked(place, &root, stream, problems);
        }
        device.insert(path.to_string(), brings_in(&stream));
        outside.insert(
            path.to_string(),
            brings_in(&without(stream.clone(), is_host)),
        );
        kept.insert(path.to_string(), stream);
    }
    if !kept.contains_key(&root) {
        for module in &place.krate.host_only_modules {
            report_undeclared(place, &root, module, problems);
        }
    }
    let brought: BTreeSet<&String> = all.values().flatten().collect();
    let first: BTreeSet<&String> = kept
        .keys()
        .filter(|path| !brought.contains(path) || **path == root || path.ends_with("/src/main.rs"))
        .collect();
    let on_device = reached(&first, &device);
    let outside_host = reached(&first, &outside);
    let host = on_device.difference(&outside_host).cloned().collect();
    kept.retain(|path, _| on_device.contains(path));
    Device { files: kept, host }
}

/// The files `first` and those that they bring in, directly or through
/// others, when each file brings in those of `brings_in`.
fn reached(
    first: &BTreeSet<&String>,
    brings_in: &BTreeMap<String, BTreeSet<String>>,
) -> BTreeSet<String> {
    let mut reached = first.clone();
    let mut work: Vec<&String> = first.iter().copied().collect();
    while let Some(path) = work.pop() {
        for target in brings_in.get(path).into_iter().flatten() {
            if reached.insert(target) {
                work.push(target);
            }
        }
    }
    reached.into_iter().cloned().collect()
}

/// The tokens `stream` of the library root `root` without the marked
/// modules of the crate `place`.
fn without_marked(
    place: Place,
    root: &str,
    stream: TokenStream,
    problems: &mut Problems,
) -> TokenStream {
    let mut trees: Vec<TokenTree> = stream.into_iter().collect();
    for module in &place.krate.host_only_modules {
        let found = declarations(&trees, module);
        if found.is_empty() {
            report_undeclared(place, root, module, problems);
        }
        for declared in &found {
            if !declared
                .attributes
                .iter()
                .any(|attribute| is_host(attribute))
            {
                problems.insert(format!(
                    "{root}:{}: the host-only module {module} is not under #[cfg({HOST})]",
                    declared.line
                ));
            }
        }
        let left_out: Vec<_> = found.into_iter().map(|declared| declared.tokens).collect();
        let mut at = 0;
        trees.retain(|_| {
            at += 1;
            !left_out.iter().any(|range| range.contains(&(at - 1)))
        });
    }
    trees.into_iter().collect()
}

fn report_undeclared(place: Place, root: &str, module: &str, problems: &mut Problems) {
    problems.insert(format!(
        "{LAYOUT}: crates.{}: host-only-modules lists {module}, which {root} does not declare",
        place.name
    ));
}

/// The items of the platform boundary in the device code `device` of the
/// crate `place`. The platform categories of the crate stand for its marked
/// modules only, so none of them would allow the item: this problem replaces
/// that of the check of library crates, which runs before and reads the
/// categories.
fn check_platform(place: Place, device: &BTreeMap<String, TokenStream>, problems: &mut Problems) {
    for (path, stream) in device {
        for hit in platform::scan(stream.clone(), &[]) {
            problems.remove(&super::platform_problem(place, path, &hit));
            problems.insert(format!(
                "{path}:{}: {} in code that runs on the device; only what the layout table marks host-only may use the platform boundary",
                hit.line, hit.item
            ));
        }
    }
}

/// The name of the library of the crate `name` in paths.
fn ident(name: &str) -> String {
    name.replace('-', "_")
}

/// The marked modules, as device code would name them.
struct Marked {
    /// The library of each crate with marked modules, with these modules and
    /// the names that its library root takes out of them.
    names: BTreeMap<String, (BTreeSet<String>, BTreeSet<String>)>,
    /// The libraries whose paths may lead to the modules: these crates and
    /// the facades, which export them.
    crates: BTreeSet<String>,
}

impl Marked {
    fn read(tree: &Tree, index: &Index) -> Marked {
        let mut marked = Marked {
            names: BTreeMap::new(),
            crates: BTreeSet::new(),
        };
        for place in index.places() {
            if place.krate.facade {
                marked.crates.insert(ident(place.name));
            }
            if place.krate.host_only_modules.is_empty() {
                continue;
            }
            let modules: BTreeSet<String> = place.krate.host_only_modules.iter().cloned().collect();
            let taken = tree
                .text(&library_root(place))
                .and_then(|text| source::tokens(text).ok())
                .map(|stream| names_from(&modules, without(stream, is_off)))
                .unwrap_or_default();
            marked.crates.insert(ident(place.name));
            marked.names.insert(ident(place.name), (modules, taken));
        }
        marked
    }

    /// What `path` uses that runs only on the host: a marked module, or
    /// something that a library root takes out of one. Code uses a module
    /// through its items, so a path that ends with the name of one names
    /// something else, as a variable, unless it is `imported`.
    fn used(&self, path: &[String], imported: bool) -> Option<String> {
        path.windows(2).enumerate().find_map(|(at, pair)| {
            let (modules, taken) = self.names.get(&pair[0])?;
            let module = modules.contains(&pair[1]) && (imported || path.len() > at + 2);
            (module || taken.contains(&pair[1])).then(|| pair.join("::"))
        })
    }

    /// The device code `device` of the crate `name` names no marked module,
    /// and nothing that a library root takes out of one, except in an item
    /// under the condition [`HOST`] and in a file that only such items bring
    /// in. A glob import does not say which names it takes, so it is a
    /// problem under the condition too.
    fn check(&self, name: &str, device: &Device, problems: &mut Problems) {
        let own = ident(name);
        let crates: Vec<&str> = self.crates.iter().map(String::as_str).collect();
        let files = device.files.iter();
        for (path, stream) in files.filter(|(path, _)| !device.host.contains(*path)) {
            // In the library root, the name of a module stands for it.
            let names: Vec<(String, Vec<String>)> = match self.names.get(&own) {
                Some((modules, _)) if path.ends_with("/src/lib.rs") => modules
                    .iter()
                    .map(|module| (module.clone(), vec![own.clone(), module.clone()]))
                    .collect(),
                _ => Vec::new(),
            };
            let mut finder = Uses {
                marked: self,
                found: BTreeSet::new(),
                globs: BTreeSet::new(),
            };
            platform::visit(stream.clone(), &crates, Some(&own), &names, &mut finder);
            // The imports under the condition count too: a name that one
            // brings in may be used outside it.
            let mut host = Vec::new();
            item_lines(stream.clone(), &is_host, &mut host);
            finder.found.retain(|(line, _)| {
                !host
                    .iter()
                    .any(|(first, last)| (first..=last).contains(&line))
            });
            for (line, used) in finder.globs {
                problems.insert(format!(
                    "{path}:{line}: a glob import from {used}, which runs only on the host; name the items"
                ));
            }
            for (line, used) in finder.found {
                problems.insert(format!(
                    "{path}:{line}: {used} runs only on the host; code that runs on the device names it only under #[cfg({HOST})]"
                ));
            }
        }
    }
}

/// The names that the `use` declarations among the items `stream` of a
/// library root take out of `modules`: those of their items, and of a module
/// itself under another name.
fn names_from(modules: &BTreeSet<String>, stream: TokenStream) -> BTreeSet<String> {
    let trees: Vec<TokenTree> = stream.into_iter().collect();
    platform::imports(&trees)
        .into_iter()
        .filter(|import| {
            import
                .segments
                .iter()
                .find(|segment| *segment != "crate" && *segment != "self")
                .is_some_and(|module| modules.contains(module))
        })
        .filter_map(|import| import.name)
        .collect()
}

/// The uses of marked modules in a file, and the glob imports from them: the
/// line and the path of each.
struct Uses<'a> {
    marked: &'a Marked,
    found: BTreeSet<(usize, String)>,
    globs: BTreeSet<(usize, String)>,
}

impl Finder for Uses<'_> {
    fn takes_glob(&self, module: &[String]) -> bool {
        self.marked.used(module, true).is_some()
    }

    fn found(&mut self, path: &[String], how: Use, line: usize) {
        let imported = matches!(how, Use::Import | Use::Glob);
        if let Some(used) = self.marked.used(path, imported) {
            let found = if how == Use::Glob {
                &mut self.globs
            } else {
                &mut self.found
            };
            found.insert((line, used));
        }
    }
}

/// The paths of `std` in a file, with the line of the first use of each,
/// and the glob imports of its modules.
#[derive(Default)]
struct StdPaths {
    paths: BTreeMap<String, usize>,
    globs: BTreeSet<(usize, String)>,
}

/// `path` up to its first segment that starts with an upper-case letter,
/// and whether it has one.
fn to_item(path: &[String]) -> (&[String], bool) {
    let item = path
        .iter()
        .position(|segment| segment.starts_with(char::is_uppercase));
    match item {
        Some(at) => (&path[..=at], true),
        None => (path, false),
    }
}

impl Finder for StdPaths {
    fn takes_glob(&self, module: &[String]) -> bool {
        module.first().is_some_and(|krate| krate == "std")
    }

    fn found(&mut self, path: &[String], how: Use, line: usize) {
        // `extern crate alloc;` brings in another crate for the scan to follow.
        let of_std = path.first().is_some_and(|krate| krate == "std");
        if !of_std || how == Use::PreludeMacro || platform::is_forbidden(path, how) {
            return;
        }
        let (item, is_item) = to_item(path);
        let mut item = item.join("::");
        if how == Use::Glob && !is_item {
            self.globs.insert((line, item));
            return;
        }
        if how == Use::Macro {
            item.push('!');
        }
        let first = self.paths.entry(item).or_insert(line);
        *first = line.min(*first);
    }
}

/// The paths of `std` that `device`, the device code of a crate, writes,
/// each with its first use. An item of the platform boundary is not one of
/// them; it is reported as such.
fn std_paths(
    device: &BTreeMap<String, TokenStream>,
    problems: &mut Problems,
) -> BTreeMap<String, FirstUse> {
    let mut written = BTreeMap::new();
    for (file, stream) in device {
        let mut finder = StdPaths::default();
        platform::visit(stream.clone(), &["std"], None, &[], &mut finder);
        for (line, module) in finder.globs {
            problems.insert(format!(
                "{file}:{line}: a glob import of {module} in code that runs on the device; name the items, which {TABLE} lists"
            ));
        }
        for (path, line) in finder.paths {
            written.entry(path).or_insert_with(|| FirstUse {
                file: file.clone(),
                line,
            });
        }
    }
    // The import of a module or of a macro beside what the crate uses it for.
    let through: BTreeSet<String> = written
        .keys()
        .flat_map(|path| {
            path.match_indices("::")
                .map(|(at, _)| &path[..at])
                .chain(path.strip_suffix('!'))
        })
        .map(str::to_string)
        .collect();
    written.retain(|path, _| !through.contains(path));
    written
}

/// The table `rows`, with the text `text`, lists what the crates write, and
/// nothing else.
fn check_table(index: &Index, text: &str, rows: &Rows, written: &Written, problems: &mut Problems) {
    let mut listed: BTreeSet<(&str, &str)> = BTreeSet::new();
    let mut before: Option<&str> = None;
    for row in &rows.paths {
        let path = row.path.get_ref().as_str();
        let at = format!("{TABLE}:{}", super::line_of(text, row.path.span().start));
        if let Some(wrong) = wrong_path(path) {
            problems.insert(format!("{at}: {path}: {wrong}"));
        }
        match before {
            Some(before) if before == path => {
                problems.insert(format!("{at}: {path} is listed twice"));
            }
            Some(before) if before > path => {
                problems.insert(format!(
                    "{at}: {path} comes after {before}; the paths are in ascending order"
                ));
            }
            _ => {}
        }
        before = Some(path);
        for (key, value) in [("purpose", &row.purpose), ("device", &row.device)] {
            if value.trim().is_empty() {
                problems.insert(format!("{at}: {path}: {key} is empty"));
            }
        }
        if row.crates.is_empty() {
            problems.insert(format!("{at}: {path}: crates is empty"));
        }
        if !row.crates.is_sorted_by(|a, b| a < b) {
            problems.insert(format!(
                "{at}: {path}: crates is not in ascending order without repeats"
            ));
        }
        let used = row.crates.iter().any(|name| {
            written
                .get(name.as_str())
                .is_some_and(|paths| paths.contains_key(path))
        });
        if !used && !row.crates.is_empty() {
            problems.insert(format!(
                "{at}: {path}: no crate of the row writes it in code that runs on the device; remove the row"
            ));
        }
        for name in &row.crates {
            listed.insert((path, name));
            if index.place(name).is_none() {
                problems.insert(format!("{at}: {path}: {LAYOUT} has no crate {name}"));
            } else if let Some(paths) = written.get(name.as_str()) {
                if used && !paths.contains_key(path) {
                    problems.insert(format!(
                        "{at}: {path}: {name} does not write it in code that runs on the device; remove the crate from the row"
                    ));
                }
            } else {
                problems.insert(format!(
                    "{at}: {path}: {name} is host-only; the table lists what runs on the device"
                ));
            }
        }
    }
    for (name, paths) in written {
        for (path, first) in paths {
            if !listed.contains(&(path.as_str(), *name)) {
                problems.insert(format!(
                    "{}:{}: {path} is not in {TABLE} for {name}, which runs on the device; use the path of core or alloc if one of them has the item, and otherwise list it",
                    first.file, first.line
                ));
            }
        }
    }
}

/// Why the table may not list `path`, if it may not.
fn wrong_path(path: &str) -> Option<String> {
    let (name, how) = match path.strip_suffix('!') {
        Some(name) => (name, Use::Macro),
        None => (path, Use::Import),
    };
    let segments: Vec<String> = name.split("::").map(str::to_string).collect();
    let is_name = |segment: &String| {
        !segment.is_empty()
            && segment
                .chars()
                .all(|char| char.is_ascii_alphanumeric() || char == '_')
    };
    if segments.len() < 2 || segments[0] != "std" || !segments.iter().all(is_name) {
        return Some("is not a path of std to an item".to_string());
    }
    if platform::is_forbidden(&segments, how) {
        return Some(
            "belongs to the platform boundary, which code that runs on the device never uses"
                .to_string(),
        );
    }
    let (item, _) = to_item(&segments);
    (item.len() < segments.len()).then(|| format!("list {} instead", item.join("::")))
}
