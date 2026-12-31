//! Goldens: the goldens step of `cargo xtask check` and the command
//! `cargo xtask golden`, which writes them. The goldens step also compares
//! the font assets of `kosmo-text` with their asset manifest, as
//! [`crate::assets`] describes.
//!
//! The goldens of a crate are in its directory `tests/golden/`: one file
//! for each golden, `<name>.px` for a pixel golden, holding a drawn buffer
//! as its crate's tests encode it, `<name>.tree` for a layout tree golden,
//! holding a layout tree or formula boxes as its crate's tests write them,
//! or `<name>.count` for a work-count golden, holding deterministic work
//! counts as text, and `MANIFEST`, with one line `<digest>  <name>` for
//! each golden: the SHA-256 of the file in 64 lowercase hexadecimal digits,
//! two spaces and the name, sorted by name. Each set in [`SETS`] names its
//! own accepted extensions, reference function, integration test file and
//! Cargo features, so relaxing a rule for a work-count set does not relax
//! the pixel and layout tree sets. Names are lowercase letters, digits and
//! `-`, and one name has one file. A test of the crate refers to a golden
//! by calling the set's reference function (`matches_golden` for pixel and
//! layout tree sets, or `matches_count_golden` for a work-count set) with
//! its name as a string literal. The crate's integration test
//! `tests/<test>.rs` (by default `tests/golden.rs`) holds the ignored tests
//! `write_goldens` and `redraw_goldens`, which the command runs (passing
//! `--features` when the set names features), no other ignored test, and no
//! `cfg` or `cfg_attr` attribute on its top-level functions or modules, nor
//! on itself unless the set names features, in which case only a single
//! crate-level `#![cfg(...)]` matching those exact features is allowed; it
//! compares goldens only inside its top-level tests other than the two
//! writers, whose attributes the goldens step reads.
//!
//! The files of goldens have at most [`MOST_BYTES_OF_ONE`] bytes each and
//! [`MOST_BYTES_OF_ALL`] together, the share of the time budget of the check
//! that goldens may take.
//!
//! The goldens step reads only tracked files and does not run Cargo. It
//! reports every problem it finds, one per line as `<path>[:<line>]:
//! <message>`, sorted by path and then by line number.

#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::process::ExitCode;
use std::str::FromStr;

use proc_macro2::{Delimiter, TokenStream, TokenTree};
use sha2::{Digest, Sha256};
use syn::ext::IdentExt;
use syn::punctuated::Punctuated;

use crate::assets::{self, Assets};
use crate::check::{self, Cmd, Facts};
use crate::repo::{self, Entry, Tree};
use crate::trusted_assets;

/// A crate whose tests compare drawings, layout trees or work counts with
/// goldens.
#[derive(Debug, Clone, Copy)]
pub struct Goldens {
    /// The directory of its workspace.
    pub workspace: &'static str,
    /// The package.
    pub package: &'static str,
    /// The directory of the crate.
    pub dir: &'static str,
    /// The integration test target (`tests/<test>.rs`) that compares and
    /// writes the goldens.
    pub test: &'static str,
    /// Cargo features passed to `write_goldens` and `redraw_goldens`, and
    /// the exact feature set that a crate-level `#![cfg(...)]` on the test
    /// file may require.
    pub features: &'static [&'static str],
    /// File extensions accepted in `tests/golden/` for this set.
    pub extensions: &'static [&'static str],
    /// The function through which a test refers to a golden of this set.
    pub reference: &'static str,
}

impl Goldens {
    /// A set of pixel and layout tree goldens with the standard test file,
    /// extensions, reference function and no feature gate.
    const fn drawn(workspace: &'static str, package: &'static str, dir: &'static str) -> Goldens {
        Goldens {
            workspace,
            package,
            dir,
            test: TEST,
            features: &[],
            extensions: &EXTENSIONS,
            reference: REFERENCE,
        }
    }
}

/// The crates with goldens. Each crate has at most one set, and a golden
/// directory elsewhere fails the step.
pub const SETS: [Goldens; 9] = [
    Goldens::drawn("framework", "kosmo-render", "framework/render"),
    Goldens::drawn("framework", "kosmo-text", "framework/text"),
    Goldens::drawn("framework", "kosmo-ui", "framework/ui"),
    Goldens::drawn("framework", "kosmo-controls", "framework/controls"),
    Goldens::drawn(
        "framework",
        "kosmo-math-controls",
        "framework/math-controls",
    ),
    Goldens::drawn("framework", "kosmo-math-layout", "framework/math-layout"),
    Goldens::drawn("display", "kosmo-compositor", "display/compositor"),
    Goldens::drawn("display", "kosmo-server", "display/server"),
    Goldens {
        workspace: "desktop",
        package: "kosmo-calc",
        dir: "desktop/calc",
        test: "work_counts",
        features: &["call-probes"],
        extensions: &[".count"],
        reference: "matches_count_golden",
    },
];

/// The default integration test of a crate with pixel or layout tree
/// goldens that compares and writes them.
const TEST: &str = "golden";

/// The ignored test that writes the goldens into the golden directory.
const WRITE: &str = "write_goldens";

/// The ignored test that draws them again into [`Goldens::redrawn`].
const REDRAW: &str = "redraw_goldens";

/// The function through which a test refers to a pixel or layout tree
/// golden.
const REFERENCE: &str = "matches_golden";

/// The extensions of pixel and layout tree goldens: `.px` for a pixel
/// golden and `.tree` for a layout tree golden.
const EXTENSIONS: [&str; 2] = [".px", ".tree"];

/// The most bytes that the file of one golden may have.
const MOST_BYTES_OF_ONE: usize = 1_000_000;

/// The most bytes that the files of all goldens together may have:
/// 3,000,000 more than when the time budget of the check was last set.
const MOST_BYTES_OF_ALL: usize = 5_590_271 + 3_000_000;

/// The file that a problem of all goldens together names: this one, which
/// holds the limit.
const SOURCE: &str = "xtask/src/golden.rs";

/// Formats `extensions` as `` `<name>.ext1` or `<name>.ext2` `` for error
/// messages.
fn extension_list(extensions: &[&str]) -> String {
    extensions
        .iter()
        .map(|extension| format!("`<name>{extension}`"))
        .collect::<Vec<_>>()
        .join(" or ")
}

/// What a file that is not a golden is told, in a golden directory accepting
/// `extensions`.
fn not_a_golden(extensions: &[&str]) -> String {
    format!(
        "is not a golden: a golden directory holds MANIFEST and a regular file {} for each golden",
        extension_list(extensions)
    )
}

impl Goldens {
    /// The golden directory.
    pub fn golden_dir(&self) -> String {
        format!("{}/tests/golden", self.dir)
    }

    /// The directory, in the workspace's ignored `target/`, into which
    /// `cargo xtask golden --verify` draws the goldens again.
    pub fn redrawn(&self) -> String {
        format!("{}/target/golden/{}", self.workspace, self.package)
    }

    /// The command that runs the ignored test `test` of the crate.
    fn writer(&self, test: &str) -> Cmd {
        let mut args = vec![
            "test".to_string(),
            "--locked".to_string(),
            "--manifest-path".to_string(),
            format!("{}/Cargo.toml", self.workspace),
            "-p".to_string(),
            self.package.to_string(),
        ];
        if !self.features.is_empty() {
            args.push("--features".to_string());
            args.push(self.features.join(","));
        }
        args.extend([
            "--test".to_string(),
            self.test.to_string(),
            "--".to_string(),
            "--ignored".to_string(),
            "--exact".to_string(),
            test.to_string(),
        ]);
        Cmd {
            program: check::cargo(),
            args,
            env: Vec::new(),
            timing: format!("{}_ms", self.package),
        }
    }
}

/// The SHA-256 digest of `bytes` in lowercase hexadecimal digits.
pub fn digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Whether `name` can name a golden: lowercase letters, digits and `-`.
fn is_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

/// The name of the golden whose file is `file` with one of `extensions`;
/// `None` for any other file.
fn golden_name<'a>(file: &'a str, extensions: &[&str]) -> Option<&'a str> {
    extensions
        .iter()
        .find_map(|extension| file.strip_suffix(extension))
        .filter(|name| is_name(name))
}

/// Whether `digest` is written as `MANIFEST` writes digests: 64 lowercase
/// hexadecimal digits.
pub fn is_digest(digest: &str) -> bool {
    digest.len() == 64
        && digest
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Problems by path and line; line 0 stands for the whole file.
#[derive(Debug, Default)]
pub struct Problems(BTreeSet<(String, usize, String)>);

impl Problems {
    /// Adds the problem `message` at `line` of `path`; line 0 stands for the
    /// whole file.
    pub fn add(&mut self, path: &str, line: usize, message: String) {
        self.0.insert((path.to_string(), line, message));
    }

    /// Each problem as `<path>[:<line>]: <message>`, in order.
    pub fn lines(&self) -> Vec<String> {
        self.0
            .iter()
            .map(|(path, line, message)| match line {
                0 => format!("{path}: {message}"),
                _ => format!("{path}:{line}: {message}"),
            })
            .collect()
    }
}

/// The goldens that a manifest lists, by name, with their lines and
/// digests. Bad lines are reported and left out.
pub fn parse_manifest(
    path: &str,
    text: &str,
    problems: &mut Problems,
) -> BTreeMap<String, (usize, String)> {
    let mut listed: BTreeMap<String, (usize, String)> = BTreeMap::new();
    let mut last: Option<&str> = None;
    for (index, line) in text.split_terminator('\n').enumerate() {
        let number = index + 1;
        let fields = line
            .split_once("  ")
            .filter(|(digest, name)| !digest.contains(' ') && !name.contains(' '));
        let Some((digest, name)) = fields else {
            problems.add(
                path,
                number,
                "expected `<digest>  <name>`: the SHA-256 digest, two spaces and the name"
                    .to_string(),
            );
            continue;
        };
        if !is_digest(digest) {
            let message = format!("`{digest}` is not 64 lowercase hexadecimal digits");
            problems.add(path, number, message);
            continue;
        }
        if !is_name(name) {
            let message =
                format!("`{name}` is not a golden name of lowercase letters, digits and `-`");
            problems.add(path, number, message);
            continue;
        }
        if let Some((first, _)) = listed.get(name) {
            let message = format!("golden {name} is listed twice, first on line {first}");
            problems.add(path, number, message);
            continue;
        }
        if let Some(before) = last.filter(|before| *before > name) {
            let message = format!("golden {name} follows {before}; lines are sorted by name");
            problems.add(path, number, message);
        }
        last = Some(name);
        listed.insert(name.to_string(), (number, digest.to_string()));
    }
    listed
}

/// The goldens that the Rust files of the crate at `dir` refer to: the
/// path, line and name of each call of `reference` with a string literal as
/// its first argument. Files that are not Rust tokens are left to the
/// layout step.
fn references(tree: &Tree, dir: &str, reference: &str) -> Vec<(String, usize, String)> {
    let mut found = Vec::new();
    for (path, text) in tree.texts() {
        if !(repo::is_within(path, dir) && path.ends_with(".rs")) {
            continue;
        }
        if let Ok(stream) = TokenStream::from_str(text) {
            scan(stream, reference, &mut |line, name| {
                found.push((path.to_string(), line, name));
            });
        }
    }
    found
}

/// The feature name of a `feature = "..."` predicate, or `None` for any
/// other meta item.
fn feature_name(meta: &syn::Meta) -> Option<String> {
    let syn::Meta::NameValue(nv) = meta else {
        return None;
    };
    if !nv.path.is_ident("feature") {
        return None;
    }
    let syn::Expr::Lit(syn::ExprLit {
        lit: syn::Lit::Str(literal),
        ..
    }) = &nv.value
    else {
        return None;
    };
    literal.suffix().is_empty().then(|| literal.value())
}

/// Whether `attr`'s path is the single identifier `name`, ignoring any `r#`
/// raw-identifier prefix so `r#cfg`, `r#cfg_attr`, `r#test` and `r#ignore`
/// cannot bypass the checker.
fn attr_is(attr: &syn::Attribute, name: &str) -> bool {
    attr.path()
        .get_ident()
        .is_some_and(|ident| ident.unraw() == name)
}

/// Whether `attr` is a `cfg(...)` predicate requiring the exact set of
/// Cargo features `expected` and nothing else (either `feature = "<f>"`
/// when `expected` has one feature, or `all(feature = "...", ...)` with no
/// duplicates and no other predicates).
fn matches_exact_features(attr: &syn::Attribute, expected: &[&str]) -> bool {
    let expected_set: BTreeSet<&str> = expected.iter().copied().collect();
    if expected_set.is_empty() || expected_set.len() != expected.len() {
        return false;
    }
    let Ok(meta) = attr.parse_args::<syn::Meta>() else {
        return false;
    };
    if let Some(name) = feature_name(&meta) {
        return expected == [name.as_str()];
    }
    let syn::Meta::List(list) = meta else {
        return false;
    };
    if !list.path.is_ident("all") {
        return false;
    }
    let Ok(items) = list.parse_args_with(Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated)
    else {
        return false;
    };
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for item in &items {
        let Some(name) = feature_name(item) else {
            return false;
        };
        if !seen.insert(name) {
            return false;
        }
    }
    seen.len() == expected_set.len() && expected_set.iter().all(|feature| seen.contains(*feature))
}

/// The names of the top-level functions of the Rust file `text` with both
/// `#[test]` and `#[ignore]`, the names of its top-level functions and
/// modules with a disallowed `cfg` or `cfg_attr` attribute (`crate`
/// standing for the file itself), and the first and last lines of its
/// top-level functions with `#[test]` other than the two writers; none when
/// it does not parse.
///
/// When `features` is empty, any `cfg` or `cfg_attr` on the crate, a
/// top-level function or a top-level module is reported. When `features` is
/// non-empty, a single crate-level `#![cfg(...)]` matching those exact
/// features is allowed; any other crate-level `cfg`, any `cfg_attr`, and
/// any `cfg` or `cfg_attr` on a top-level function or module is still
/// reported.
fn ignored_tests(
    text: &str,
    features: &[&str],
) -> (BTreeSet<String>, BTreeSet<String>, Vec<(usize, usize)>) {
    let Ok(file) = syn::parse_file(text) else {
        return Default::default();
    };
    let has = |attrs: &[syn::Attribute], names: &[&str]| {
        attrs
            .iter()
            .any(|attr| names.iter().any(|name| attr_is(attr, name)))
    };
    let (mut ignored, mut conditional, mut tested) = (BTreeSet::new(), BTreeSet::new(), Vec::new());
    let crate_cfgs: Vec<&syn::Attribute> = file
        .attrs
        .iter()
        .filter(|attr| attr_is(attr, "cfg"))
        .collect();
    let bad_crate_cfg = has(&file.attrs, &["cfg_attr"])
        || crate_cfgs.len() > 1
        || crate_cfgs
            .first()
            .is_some_and(|attr| !matches_exact_features(attr, features));
    if bad_crate_cfg {
        conditional.insert("crate".to_string());
    }
    for item in &file.items {
        let (name, attrs) = match item {
            syn::Item::Fn(function) => (function.sig.ident.to_string(), &function.attrs),
            syn::Item::Mod(module) => (module.ident.to_string(), &module.attrs),
            _ => continue,
        };
        if has(attrs, &["cfg", "cfg_attr"]) {
            conditional.insert(name.clone());
        }
        if let syn::Item::Fn(function) = item
            && has(attrs, &["test"])
        {
            if ![WRITE, REDRAW].contains(&name.as_str()) {
                let first = function.sig.fn_token.span.start().line;
                tested.push((first, function.block.brace_token.span.close().end().line));
            }
            if has(attrs, &["ignore"]) {
                ignored.insert(name);
            }
        }
    }
    (ignored, conditional, tested)
}

fn scan(stream: TokenStream, reference: &str, found: &mut dyn FnMut(usize, String)) {
    let trees: Vec<TokenTree> = stream.into_iter().collect();
    for (at, tree) in trees.iter().enumerate() {
        match tree {
            TokenTree::Group(group) => scan(group.stream(), reference, found),
            TokenTree::Ident(ident) if ident == reference => {
                let Some(TokenTree::Group(args)) = trees.get(at + 1) else {
                    continue;
                };
                if args.delimiter() != Delimiter::Parenthesis {
                    continue;
                }
                if let Some(TokenTree::Literal(literal)) = args.stream().into_iter().next()
                    && let syn::Lit::Str(name) = syn::Lit::new(literal.clone())
                {
                    found(literal.span().start().line, name.value());
                }
            }
            _ => {}
        }
    }
}

/// Whether `path` lies in a directory `tests/golden`.
fn in_golden_dir(path: &str) -> bool {
    path.starts_with("tests/golden/") || path.contains("/tests/golden/")
}

/// The goldens that the step counts.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Counted {
    /// How many goldens the manifests list.
    pub listed: usize,
    /// The bytes of all files of goldens together.
    pub bytes: usize,
    /// The bytes of the largest file of a golden.
    pub largest: usize,
}

/// Checks the goldens of `sets` in `tree`, that no golden directory lies
/// elsewhere, and that the goldens are not larger than the time budget of
/// the check allows, each and together. Returns what it counted.
pub fn check(tree: &Tree, sets: &[Goldens], problems: &mut Problems) -> Counted {
    let dirs: Vec<String> = sets.iter().map(Goldens::golden_dir).collect();
    for (path, _) in tree.entries() {
        if in_golden_dir(path) && !dirs.iter().any(|dir| repo::is_within(path, dir)) {
            let message = "is in a golden directory that `cargo xtask golden` does not write";
            problems.add(path, 0, message.to_string());
        }
    }
    let mut counted = Counted::default();
    for set in sets {
        check_set(tree, set, &mut counted, problems);
    }
    if counted.bytes > MOST_BYTES_OF_ALL {
        let message = format!(
            "the goldens have {} bytes together; the time budget of the check allows {MOST_BYTES_OF_ALL}",
            counted.bytes
        );
        problems.add(SOURCE, 0, message);
    }
    counted
}

/// Checks the goldens of `set` and adds them to `counted`.
fn check_set(tree: &Tree, set: &Goldens, counted: &mut Counted, problems: &mut Problems) {
    let dir = set.golden_dir();
    let manifest = format!("{dir}/MANIFEST");
    let mut files: BTreeMap<&str, (&str, &[u8])> = BTreeMap::new();
    for (path, entry) in tree.entries() {
        let Some(file) = path
            .strip_prefix(&dir)
            .and_then(|rest| rest.strip_prefix('/'))
        else {
            continue;
        };
        match (golden_name(file, set.extensions), entry) {
            _ if path == manifest => {}
            (Some(name), Entry::File(_)) if files.contains_key(name) => {
                let message = format!("golden {name} has a second file; one name has one file");
                problems.add(path, 0, message);
            }
            (Some(name), Entry::File(bytes)) => {
                files.insert(name, (path, bytes.as_slice()));
            }
            _ => problems.add(path, 0, not_a_golden(set.extensions)),
        }
    }
    for (path, bytes) in files.values() {
        counted.bytes += bytes.len();
        counted.largest = counted.largest.max(bytes.len());
        if bytes.len() > MOST_BYTES_OF_ONE {
            let message = format!(
                "has {} bytes; the time budget of the check allows {MOST_BYTES_OF_ONE} for one golden",
                bytes.len()
            );
            problems.add(path, 0, message);
        }
    }
    let listed = match tree.entry(&manifest) {
        None => BTreeMap::new(),
        Some(Entry::File(bytes)) => match std::str::from_utf8(bytes) {
            Ok(text) => parse_manifest(&manifest, text, problems),
            Err(_) => {
                problems.add(&manifest, 0, "is not UTF-8".to_string());
                BTreeMap::new()
            }
        },
        Some(_) => {
            problems.add(&manifest, 0, "is not a regular file".to_string());
            BTreeMap::new()
        }
    };
    let references = references(tree, set.dir, set.reference);
    let referenced: BTreeSet<&str> = references
        .iter()
        .map(|(_, _, name)| name.as_str())
        .collect();
    for (name, (line, listed_digest)) in &listed {
        match files.get(name.as_str()) {
            None => problems.add(&manifest, *line, format!("golden {name} has no file")),
            Some((path, bytes)) => {
                let actual = digest(bytes);
                if actual != *listed_digest {
                    let message = format!(
                        "SHA-256 {actual} differs from MANIFEST; goldens change only through cargo xtask golden"
                    );
                    problems.add(path, 0, message);
                }
            }
        }
        if !referenced.contains(name.as_str()) {
            let message = format!("golden {name} is not referenced by any test");
            problems.add(&manifest, *line, message);
        }
    }
    for (name, (path, _)) in &files {
        if !listed.contains_key(*name) {
            problems.add(path, 0, format!("golden {name} is not in MANIFEST"));
        }
    }
    for (path, line, name) in &references {
        if !listed.contains_key(name) {
            problems.add(path, *line, format!("golden {name} is not in MANIFEST"));
        }
    }
    let tests = format!("{}/tests/{}.rs", set.dir, set.test);
    let (ignored, conditional, tested) = tree
        .text(&tests)
        .map(|text| ignored_tests(text, set.features))
        .unwrap_or_default();
    for (path, line, name) in &references {
        if *path == tests
            && !tested
                .iter()
                .any(|&(first, last)| (first..=last).contains(line))
        {
            let message = format!("golden {name} is compared outside the top-level tests");
            problems.add(&tests, *line, message);
        }
    }
    for name in &conditional {
        let message = if set.features.is_empty() {
            format!(
                "compiles `{name}` only under a `cfg`; the tests of the goldens run on every target"
            )
        } else {
            format!(
                "compiles `{name}` only under a `cfg`; only a crate-level `#![cfg(...)]` for the set's features is allowed"
            )
        };
        problems.add(&tests, 0, message);
    }
    for writer in [WRITE, REDRAW] {
        if !ignored.contains(writer) {
            let message =
                format!("has no ignored test `{writer}`, which `cargo xtask golden` runs");
            problems.add(&tests, 0, message);
        }
    }
    for name in ignored
        .iter()
        .filter(|name| ![WRITE, REDRAW].contains(&name.as_str()))
    {
        let message =
            format!("ignores the test `{name}`; only the writers of the goldens are ignored");
        problems.add(&tests, 0, message);
    }
    counted.listed += listed.len();
}

/// The goldens step on the tracked files: the goldens, the font assets of
/// `kosmo-text`, and the pre-generated trusted-presentation assets of
/// `kosmo-server`.
pub fn run(root: &Path, facts: &mut Facts) -> Result<(), String> {
    report(&Tree::load(root)?, &SETS, Some(&assets::FONTS), true, facts)
}

/// The goldens step on `tree`: prints and records how many goldens the
/// manifests of `sets` list and how many bytes their files have, all
/// together and the largest, how many fonts the asset manifest of `fonts`
/// lists (none without `fonts`), and, when `check_trusted` is `true`, how many
/// trusted-presentation assets `display/server/assets/trusted/MANIFEST.toml`
/// lists, and fails with every problem of all checked sets.
pub fn report(
    tree: &Tree,
    sets: &[Goldens],
    fonts: Option<&Assets>,
    check_trusted: bool,
    facts: &mut Facts,
) -> Result<(), String> {
    let mut problems = Problems::default();
    let Counted {
        listed,
        bytes,
        largest,
    } = check(tree, sets, &mut problems);
    let dirs: Vec<String> = sets.iter().map(Goldens::golden_dir).collect();
    println!(
        "goldens: {listed} in {}; {bytes} bytes, the largest {largest}",
        dirs.join(", ")
    );
    facts.push(("goldens".to_string(), listed.to_string()));
    facts.push(("golden_bytes".to_string(), bytes.to_string()));
    facts.push(("largest_golden_bytes".to_string(), largest.to_string()));
    let count = fonts.map_or(0, |assets| assets::check(tree, assets, &mut problems));
    let dir = fonts.map_or("", |assets| assets.dir);
    println!("font assets: {count} fonts in {dir}");
    facts.push(("fonts".to_string(), count.to_string()));
    if check_trusted {
        let count = trusted_assets::check(tree, &mut problems);
        println!("trusted assets: {count} assets in {}", trusted_assets::DIR);
        facts.push(("trusted_assets".to_string(), count.to_string()));
    }
    let lines = problems.lines();
    if lines.is_empty() {
        Ok(())
    } else {
        Err(lines.join("\n"))
    }
}

/// The files of the goldens with one of `extensions` in the directory `dir`
/// on disk, by name. Files whose names start with `.`, such as `.DS_Store`,
/// are left out; any other file but `MANIFEST`, and a second file of one
/// name, is an error, which names the first such file in the order of file
/// names.
fn files_in(dir: &Path, extensions: &[&str]) -> Result<BTreeMap<String, String>, String> {
    let shown = dir.display();
    let entries = fs::read_dir(dir).map_err(|error| format!("cannot read {shown}: {error}"))?;
    let mut found = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| format!("cannot read {shown}: {error}"))?;
        let file = entry.file_name().to_string_lossy().into_owned();
        if file == "MANIFEST" || file.starts_with('.') {
            continue;
        }
        found.push((file, entry.file_type().is_ok_and(|kind| kind.is_file())));
    }
    // The order of `read_dir` depends on the file system; taking the files
    // in the order of their names makes the outcome independent of it.
    found.sort();
    let mut files = BTreeMap::new();
    for (file, is_file) in found {
        let Some(name) = golden_name(&file, extensions).filter(|_| is_file) else {
            return Err(format!(
                "{shown}/{file} is not a golden {}",
                extension_list(extensions)
            ));
        };
        if let Some(first) = files.insert(name.to_string(), file.clone()) {
            return Err(format!(
                "{shown}/{file} is a second file of the golden {name}, beside {first}"
            ));
        }
    }
    Ok(files)
}

/// The digests of the goldens with one of `extensions` in the directory
/// `dir` on disk, by name, with the files that [`files_in`] finds.
pub fn digests_in(dir: &Path, extensions: &[&str]) -> Result<BTreeMap<String, String>, String> {
    let shown = dir.display();
    let mut digests = BTreeMap::new();
    for (name, file) in files_in(dir, extensions)? {
        let bytes = fs::read(dir.join(&file))
            .map_err(|error| format!("cannot read {shown}/{file}: {error}"))?;
        digests.insert(name, digest(&bytes));
    }
    Ok(digests)
}

/// The text of a manifest of `digests`.
pub fn manifest_text(digests: &BTreeMap<String, String>) -> String {
    digests
        .iter()
        .map(|(name, digest)| format!("{digest}  {name}\n"))
        .collect()
}

/// `cargo xtask golden`: runs the writers of the goldens of each crate and
/// writes its `MANIFEST`.
pub fn update(root: &Path) -> ExitCode {
    let result = SETS.iter().try_for_each(|set| {
        let count = write_set(root, set, || check::run_command(root, &set.writer(WRITE)))?;
        let dir = set.golden_dir();
        println!("golden: wrote {dir}/MANIFEST with {count} goldens");
        Ok::<(), String>(())
    });
    finish(result)
}

/// Writes the goldens of `set` in the working copy at `root` with `write`
/// and then its `MANIFEST`, and returns how many goldens it lists. The
/// goldens are removed first, so the file of a golden whose scene is gone
/// goes too; it fails when `write` leaves no golden.
fn write_set(
    root: &Path,
    set: &Goldens,
    write: impl FnOnce() -> Result<(), String>,
) -> Result<usize, String> {
    let dir = set.golden_dir();
    let path = root.join(&dir);
    if path.is_dir() {
        for file in files_in(&path, set.extensions)?.values() {
            let file = format!("{dir}/{file}");
            fs::remove_file(root.join(&file))
                .map_err(|error| format!("cannot remove {file}: {error}"))?;
        }
    }
    write()?;
    let digests = digests_in(&path, set.extensions)?;
    if digests.is_empty() {
        return Err(format!(
            "golden: the test {WRITE} of {} wrote no golden into {dir}",
            set.package
        ));
    }
    fs::write(path.join("MANIFEST"), manifest_text(&digests))
        .map_err(|error| format!("cannot write {dir}/MANIFEST: {error}"))?;
    Ok(digests.len())
}

/// `cargo xtask golden --verify`: draws the goldens of each crate again
/// into its [`Goldens::redrawn`] directory and compares each digest with
/// `MANIFEST`.
pub fn verify(root: &Path) -> ExitCode {
    verify_with(root, &SETS, check::run_command)
}

/// Runs [`verify`] over `sets` using `run_writer` to execute each crate's
/// redraw command.
fn verify_with<F>(root: &Path, sets: &[Goldens], mut run_writer: F) -> ExitCode
where
    F: FnMut(&Path, &Cmd) -> Result<(), String>,
{
    let (mut compared, mut differ) = (0, 0);
    let result = sets.iter().try_for_each(|set| {
        let out = root.join(set.redrawn());
        match fs::remove_dir_all(&out) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                return Err(format!("cannot remove {}: {error}", set.redrawn()));
            }
            _ => {}
        }
        run_writer(root, &set.writer(REDRAW))?;
        let drawn = digests_in(&out, set.extensions)?;
        let manifest = format!("{}/MANIFEST", set.golden_dir());
        let text = fs::read_to_string(root.join(&manifest))
            .map_err(|error| format!("cannot read {manifest}: {error}"))?;
        let mut problems = Problems::default();
        let listed = parse_manifest(&manifest, &text, &mut problems);
        if !problems.lines().is_empty() {
            return Err(problems.lines().join("\n"));
        }
        println!("golden: {} drawn into {}", set.golden_dir(), set.redrawn());
        let (lines, differing) = compare_digests(&drawn, &listed);
        for line in &lines {
            println!("{line}");
        }
        compared += lines.len();
        differ += differing;
        Ok(())
    });
    finish(result.and_then(|()| verdict(compared, differ)))
}

/// The outcome of `--verify` when `differ` of the `compared` goldens differ.
fn verdict(compared: usize, differ: usize) -> Result<(), String> {
    if differ == 0 {
        Ok(())
    } else {
        Err(format!(
            "golden: {differ} of {compared} goldens differ from MANIFEST"
        ))
    }
}

/// The lines that `--verify` prints for the digests `drawn` against
/// `listed`, by name, and how many goldens differ; a golden drawn but not
/// listed, or listed but not drawn, differs.
fn compare_digests(
    drawn: &BTreeMap<String, String>,
    listed: &BTreeMap<String, (usize, String)>,
) -> (Vec<String>, usize) {
    let names: BTreeSet<&String> = drawn.keys().chain(listed.keys()).collect();
    let mut lines = Vec::new();
    let mut differ = 0;
    for name in names {
        let new = drawn.get(name).map_or("-", String::as_str);
        let old = listed.get(name).map_or("-", |(_, digest)| digest.as_str());
        let result = if new == old { "same" } else { "differs" };
        differ += usize::from(new != old);
        lines.push(format!("{name}: drawn {new}, MANIFEST {old}: {result}"));
    }
    (lines, differ)
}

fn finish(result: Result<(), String>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
