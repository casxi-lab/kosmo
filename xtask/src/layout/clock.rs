//! The test clock: test code takes time only from an injected clock, so it
//! never calls `std::thread::sleep` or `std::time::SystemTime::now`.
//!
//! Test code is, in each crate of the table and each tool workspace: every
//! Rust file under `tests/`, `benches/` and `examples/`; under `src/`, the
//! items under `#[test]` or a `cfg` attribute whose condition names `test`
//! outside `not(...)`, such as `#[cfg(test)]`, and the files of the
//! modules that they declare or include, with the modules that those
//! declare in turn; the whole `src/` of `kosmo-testkit` and of the crates
//! of the conformance and integration-test layers; and the doc tests under
//! `src/`, the Rust code blocks of doc comments. The scan of the platform
//! boundary finds the uses, so imports, renames and glob imports are
//! followed, and comments and string literals never match. An item is test
//! code by its lines, from its first attribute to its end.

use std::collections::{BTreeMap, BTreeSet};

use proc_macro2::{Delimiter, Group, Ident, Punct, Spacing, Span, TokenStream, TokenTree};

use super::source::{self, is_punct};
use super::{Index, Problems, platform, resolve};
use crate::repo::{self, Tree};

/// The crate whose whole `src/` is test support.
const TESTKIT: &str = "kosmo-testkit";

/// The layers of conformance tests and integration tests.
const TEST_LAYERS: [&str; 2] = ["D4", "F4"];

/// The directories of a crate whose Rust files are tests.
const TEST_DIRS: [&str; 3] = ["tests", "benches", "examples"];

/// The keywords of the items that end with a `{ ... }` unless a `;` comes
/// first.
const BRACED: [&str; 9] = [
    "fn",
    "mod",
    "impl",
    "trait",
    "struct",
    "enum",
    "union",
    "extern",
    "macro_rules",
];

/// The keywords of the expressions that end with their `{ ... }`, as a
/// statement also without a `;`.
const BLOCKS: [&str; 5] = ["if", "match", "for", "while", "loop"];

/// The tags of a fenced code block that rustdoc runs as Rust, besides
/// those that start with `rust`, `edition` or `ignore-` and error codes
/// such as `E0277`.
const RUST_TAGS: [&str; 5] = [
    "should_panic",
    "no_run",
    "compile_fail",
    "test_harness",
    "standalone_crate",
];

/// The lines of a document or a code block, each with its line in the
/// file.
type Lines = Vec<(usize, String)>;

/// A Rust file of a crate: its tokens, the lines of its test items and the
/// modules and Rust files that it declares or includes.
struct Read {
    stream: TokenStream,
    /// Whether the text holds `sleep` or `now`, without which no use is
    /// found.
    names: bool,
    tests: Vec<(usize, usize)>,
    brings_in: Vec<source::SourcePath>,
}

impl Read {
    fn in_test(&self, line: usize) -> bool {
        self.tests
            .iter()
            .any(|(first, last)| (*first..=*last).contains(&line))
    }
}

/// The test clock of every crate of the table and every tool workspace.
pub fn check(tree: &Tree, index: &Index, problems: &mut Problems) {
    let crates = index.places().map(|place| {
        let all = place.name == TESTKIT || TEST_LAYERS.contains(&place.krate.layer.as_str());
        (place.krate.path.as_str(), all)
    });
    let tools = index
        .layout
        .tools
        .values()
        .map(|tool| (tool.path.as_str(), false));
    for (dir, all) in crates.chain(tools) {
        check_crate(tree, dir, all, problems);
    }
}

/// The test clock of the crate in `dir`, all of whose `src/` is test code
/// when `all` holds. A file whose tokens cannot be read is reported by the
/// repository boundary instead.
fn check_crate(tree: &Tree, dir: &str, all: bool, problems: &mut Problems) {
    let src = format!("{dir}/src");
    let mut reads = BTreeMap::new();
    let mut test_files = BTreeSet::new();
    for (path, text) in tree
        .texts()
        .filter(|(path, _)| super::is_rust_under(path, dir))
    {
        let Ok(stream) = source::tokens(text) else {
            continue;
        };
        let brings_in = source::code_files(stream.clone(), super::stem(path));
        let mut tests = Vec::new();
        item_lines(stream.clone(), &is_test_attribute, &mut tests);
        let under_tests = TEST_DIRS
            .iter()
            .any(|tests| repo::is_within(path, &format!("{dir}/{tests}")));
        if under_tests || (all && repo::is_within(path, &src)) {
            test_files.insert(path.to_string());
        }
        reads.insert(
            path.to_string(),
            Read {
                stream,
                names: text.contains("sleep") || text.contains("now"),
                tests,
                brings_in,
            },
        );
    }
    // The files that test code declares or includes are test code, and so
    // are those that they declare or include in turn.
    let mut work: Vec<(String, bool)> =
        test_files.iter().map(|path| (path.clone(), true)).collect();
    work.extend(reads.keys().map(|path| (path.clone(), false)));
    while let Some((path, whole)) = work.pop() {
        let Some(read) = reads.get(&path) else {
            continue;
        };
        for found in &read.brings_in {
            if !whole && !read.in_test(found.line) {
                continue;
            }
            for candidate in &found.candidates {
                if let Ok(target) = resolve(tree, repo::parent(&path), candidate)
                    && reads.contains_key(&target)
                    && test_files.insert(target.clone())
                {
                    work.push((target, true));
                }
            }
        }
    }
    for (path, read) in &reads {
        let whole = test_files.contains(path);
        if read.names && (whole || !read.tests.is_empty()) {
            for hit in platform::clock_reads(read.stream.clone()) {
                if whole || read.in_test(hit.line) {
                    report(path, hit.line, &hit.item, problems);
                }
            }
        }
        if repo::is_within(path, &src) {
            check_doc_tests(path, read.stream.clone(), problems);
        }
    }
}

fn report(path: &str, line: usize, item: &str, problems: &mut Problems) {
    problems.insert(format!(
        "{path}:{line}: {item} in test code; tests take time from an injected clock"
    ));
}

/// The attribute brackets at `at`, after `#` or `#!`, and the index after
/// them.
pub(super) fn attribute_at(trees: &[TokenTree], at: usize) -> Option<(&Group, usize)> {
    if !is_punct(trees.get(at), '#') {
        return None;
    }
    let bang = usize::from(is_punct(trees.get(at + 1), '!'));
    match trees.get(at + 1 + bang) {
        Some(TokenTree::Group(group)) if group.delimiter() == Delimiter::Bracket => {
            Some((group, at + 2 + bang))
        }
        _ => None,
    }
}

/// Whether the attribute `attribute` makes what it stands on test code:
/// `test`, or `cfg` with a condition that names `test` outside `not(...)`.
fn is_test_attribute(attribute: &Group) -> bool {
    let inner: Vec<TokenTree> = attribute.stream().into_iter().collect();
    match inner.as_slice() {
        [TokenTree::Ident(test)] => test == "test",
        [TokenTree::Ident(cfg), TokenTree::Group(condition)] => {
            cfg == "cfg"
                && condition.delimiter() == Delimiter::Parenthesis
                && names_test(condition.stream())
        }
        _ => false,
    }
}

fn names_test(condition: TokenStream) -> bool {
    let trees: Vec<TokenTree> = condition.into_iter().collect();
    trees.iter().enumerate().any(|(at, tree)| match tree {
        TokenTree::Ident(ident) => ident == "test",
        TokenTree::Group(group) => {
            let negated = at.checked_sub(1).is_some_and(
                |before| matches!(&trees[before], TokenTree::Ident(not) if not == "not"),
            );
            !negated && names_test(group.stream())
        }
        _ => false,
    })
}

fn end_line(tree: &TokenTree) -> usize {
    tree.span().end().line
}

/// The lines of the items in `stream`, at any depth, that have an attribute
/// for which `wanted` holds, from the first attribute of each to its end. An
/// inner attribute, as `#![cfg(test)]`, stands on all of `stream`.
pub(super) fn item_lines(
    stream: TokenStream,
    wanted: &dyn Fn(&Group) -> bool,
    found: &mut Vec<(usize, usize)>,
) {
    let trees: Vec<TokenTree> = stream.into_iter().collect();
    let mut at = 0;
    // The line of the first of the attributes right before `at`.
    let mut attributes = None;
    while at < trees.len() {
        if let Some((attribute, after)) = attribute_at(&trees, at) {
            let line = trees[at].span().start().line;
            let first = attributes.take().unwrap_or(line);
            if !wanted(attribute) {
                attributes = Some(first);
                at = after;
                continue;
            }
            if is_punct(trees.get(at + 1), '!') {
                let last = trees.last().map_or(first, end_line);
                found.push((trees[0].span().start().line, last));
                return;
            }
            let end = item_end(&trees, after);
            found.push((first, end_line(&trees[end])));
            at = end + 1;
            continue;
        }
        attributes = None;
        if let TokenTree::Group(group) = &trees[at] {
            item_lines(group.stream(), wanted, found);
        }
        at += 1;
    }
}

/// The index of the last token of the item, field or statement whose
/// further attributes start at `at`: that of [`block_end`]; a `;`; unless
/// it is a `let` statement, for an item of [`BRACED`] or a macro call the
/// first `{ ... }` outside angle brackets, for an arm of a `match` the end of
/// a block after its `=>`, and otherwise a `,` outside angle brackets; or the
/// last token of `trees`.
pub(super) fn item_end(trees: &[TokenTree], mut at: usize) -> usize {
    while let Some((_, after)) = attribute_at(trees, at) {
        at = after;
    }
    if let Some(end) = block_end(trees, at) {
        return end;
    }
    // The pattern and the value of a `let` statement may hold `,` and
    // `{ ... }`.
    let statement = matches!(trees.get(at), Some(TokenTree::Ident(ident)) if ident == "let");
    let mut braced = false;
    // After a `:`, as in the type of a field, a keyword starts no item.
    let mut typed = false;
    let mut angles = 0_usize;
    // In the value of an arm a `<` may be a comparison.
    let mut arm = false;
    let follows = |index: usize, wanted: char| {
        is_punct(index.checked_sub(1).and_then(|i| trees.get(i)), wanted)
    };
    for (index, tree) in trees.iter().enumerate().skip(at) {
        match tree {
            TokenTree::Punct(punct) => match punct.as_char() {
                ';' => return index,
                ',' if angles == 0 && !braced && !statement => return index,
                '<' if !arm || angles > 0 || opens_arguments(trees, index) => angles += 1,
                // The arrow of a function type closes no angle bracket.
                '>' if follows(index, '-') => {}
                '>' if follows(index, '=') => {
                    // An arm: a `<` in its guard opened no angle bracket,
                    // and a keyword in its guard or value, as in a cast to
                    // a function pointer, starts no item.
                    angles = 0;
                    braced = false;
                    arm = true;
                    if let Some(end) = block_end(trees, index + 1) {
                        return end;
                    }
                }
                '>' => angles = angles.saturating_sub(1),
                ':' => typed = true,
                _ => {}
            },
            TokenTree::Ident(ident) if angles == 0 && !typed && !arm => {
                braced |= BRACED.contains(&ident.to_string().as_str());
            }
            TokenTree::Group(group)
                if group.delimiter() == Delimiter::Brace
                    && angles == 0
                    && !statement
                    && (braced || follows(index, '!')) =>
            {
                return index;
            }
            _ => {}
        }
    }
    trees.len().saturating_sub(1)
}

/// The index of the last token of the expression at `at` that ends with a
/// `{ ... }` as a statement: one of [`BLOCKS`], an `if` with every `else`,
/// or a block, also with a label or after `unsafe` or `const`; if a method
/// call or a `?` follows it, the `;`, or the `,` of an arm or a list, that
/// ends the whole expression.
fn block_end(trees: &[TokenTree], mut at: usize) -> Option<usize> {
    let is_block = |at: usize| {
        matches!(trees.get(at), Some(TokenTree::Group(group))
            if group.delimiter() == Delimiter::Brace)
    };
    // The label of a loop or of a block, `'name:`.
    if is_punct(trees.get(at), '\'') {
        at += 3;
    }
    let starts = match trees.get(at) {
        Some(TokenTree::Ident(word)) => {
            let word = word.to_string();
            BLOCKS.contains(&word.as_str())
                || (["unsafe", "const"].contains(&word.as_str()) && is_block(at + 1))
        }
        _ => is_block(at),
    };
    if !starts {
        return None;
    }
    // A block in the condition of an `if` or a `while`, in the value of a
    // `match` or in the iterator of a `for` does not end it: one right after
    // the keyword or the `in`, after a later `unsafe` or `const`, or after an
    // operator, which the `>` that closes generic arguments is not.
    let in_head = |index: usize, closed: bool| {
        index > at
            && match &trees[index - 1] {
                TokenTree::Ident(word) => {
                    ["if", "while", "match", "in"].contains(&word.to_string().as_str())
                        || index - 1 > at && (word == "unsafe" || word == "const")
                }
                TokenTree::Punct(punct) => !['.', '?'].contains(&punct.as_char()) && !closed,
                _ => false,
            }
    };
    // Nor do braces in the pattern of a `let` or of a `for`.
    let goes_on = |after: Option<&TokenTree>| match after {
        Some(TokenTree::Ident(word)) => word == "else" || word == "in",
        Some(TokenTree::Punct(punct)) => ['=', '|', '.', '?'].contains(&punct.as_char()),
        _ => false,
    };
    // Whether a block has come that does not end the expression.
    let mut goes = false;
    // The generic arguments that are open, and whether the token before
    // closed some.
    let mut open = 0_usize;
    let mut closed = false;
    for index in at..trees.len() {
        if is_block(index) && !in_head(index, closed) {
            if !goes_on(trees.get(index + 1)) {
                return Some(index);
            }
            goes = true;
        }
        closed = false;
        if let TokenTree::Punct(punct) = &trees[index] {
            match punct.as_char() {
                ';' => return Some(index),
                ',' if goes && open == 0 => return Some(index),
                '<' if open > 0 || opens_arguments(trees, index) => open += 1,
                // The arrow of a function type closes no angle bracket.
                '>' if open > 0 && !is_punct(trees.get(index - 1), '-') => {
                    open -= 1;
                    closed = true;
                }
                _ => {}
            }
        }
    }
    None
}

/// The words that come before the path of a type behind a pointer.
const BEFORE_TYPE: [&str; 3] = ["mut", "const", "dyn"];

/// Whether the `<` at `at` in an expression opens generic arguments: after
/// `::`; after a mark that ends no value, as in `=> <T as A>::B`, but not
/// after a keyword; and after the path of a type, which follows `as`, `:` or
/// `->`, behind pointers too. Rust reads no `<` after the type of a cast as a
/// comparison.
fn opens_arguments(trees: &[TokenTree], at: usize) -> bool {
    let mark = |at: Option<usize>| match at.and_then(|at| trees.get(at)) {
        Some(TokenTree::Punct(punct)) => Some(punct.as_char()),
        _ => None,
    };
    let word = |at: Option<usize>| match at.and_then(|at| trees.get(at)) {
        Some(TokenTree::Ident(word)) => Some(word.to_string()),
        _ => None,
    };
    let before_type =
        |at: Option<usize>| word(at).is_some_and(|word| BEFORE_TYPE.contains(&word.as_str()));
    let arrow = |at: Option<usize>, stem: char| {
        mark(at) == Some('>') && mark(at.and_then(|at| at.checked_sub(1))) == Some(stem)
    };
    if mark(Some(at + 1)) == Some('=') {
        return false;
    }
    let before = at.checked_sub(1);
    match mark(before) {
        // The second `<` of a shift, and what follows a value.
        Some('<' | '?') => return false,
        Some('>') => return arrow(before, '=') || arrow(before, '-'),
        Some(_) => return true,
        None => {}
    }
    // The first token of the path, and then of the pointers before it.
    let mut first = before;
    loop {
        if word(first).is_none() {
            return false;
        }
        let back = |by: usize| first.and_then(|at| at.checked_sub(by));
        if mark(back(1)) != Some(':') || mark(back(2)) != Some(':') {
            break;
        }
        let segment = back(3);
        if word(segment).is_none_or(|word| word == "as") {
            first = back(2);
            break;
        }
        first = segment;
    }
    let mut before = first.and_then(|at| at.checked_sub(1));
    while matches!(mark(before), Some('&' | '*' | '\''))
        || before_type(before)
        || word(before).is_some() && mark(before.and_then(|at| at.checked_sub(1))) == Some('\'')
    {
        before = before.and_then(|at| at.checked_sub(1));
    }
    mark(before) == Some(':') || word(before).is_some_and(|word| word == "as") || arrow(before, '-')
}

/// The doc tests of the file `path` with the tokens `stream`: the uses in
/// each Rust code block of its doc comments, and a block whose tokens
/// cannot be read.
fn check_doc_tests(path: &str, stream: TokenStream, problems: &mut Problems) {
    let mut blocks = Vec::new();
    doc_blocks(stream, &|_| true, &mut blocks);
    for block in blocks {
        let Some(&(start, _)) = block.first() else {
            continue;
        };
        let at = |line: usize| {
            block
                .get(line.saturating_sub(1))
                .map_or(start, |(at, _)| *at)
        };
        let text: Vec<&str> = block.iter().map(|(_, text)| text.as_str()).collect();
        match source::tokens(&text.join("\n")) {
            Ok(tokens) => {
                for hit in platform::clock_reads(tokens) {
                    report(path, at(hit.line), &hit.item, problems);
                }
            }
            Err((line, error)) => {
                problems.insert(format!(
                    "{path}:{}: the doc test cannot be read as Rust tokens: {error}; the layout step reads doc tests for the test clock",
                    at(line)
                ));
            }
        }
    }
}

/// The Rust code blocks of the doc comments in `stream`, at any depth, as
/// their lines with the line of each in the file. `holds` says of the
/// condition of a `cfg_attr`, which inside another is `all` of both,
/// whether to read the docs that it adds.
pub(super) fn doc_blocks(
    stream: TokenStream,
    holds: &dyn Fn(TokenStream) -> bool,
    found: &mut Vec<Lines>,
) {
    let trees: Vec<TokenTree> = stream.into_iter().collect();
    // The lines of the doc attributes of one run of attributes, which
    // rustdoc reads as one document.
    let mut lines = Vec::new();
    let mut at = 0;
    while at < trees.len() {
        if let Some((attribute, after)) = attribute_at(&trees, at) {
            doc_lines(attribute.stream(), None, holds, &mut lines);
            at = after;
            continue;
        }
        code_blocks(&std::mem::take(&mut lines), found);
        if let TokenTree::Group(group) = &trees[at] {
            doc_blocks(group.stream(), holds, found);
        }
        at += 1;
    }
    code_blocks(&lines, found);
}

/// The lines of the doc attribute `attribute`, `doc = "..."`, also inside
/// a `cfg_attr`, with the line of each. `outer` is the condition of the
/// `cfg_attr` around it, without which `holds` it adds no lines. In a block
/// doc comment whose later lines all start with `*`, that `*` is not part
/// of them.
fn doc_lines(
    attribute: TokenStream,
    outer: Option<&TokenStream>,
    holds: &dyn Fn(TokenStream) -> bool,
    lines: &mut Lines,
) {
    let inner: Vec<TokenTree> = attribute.into_iter().collect();
    if let [TokenTree::Ident(name), TokenTree::Group(arguments)] = inner.as_slice()
        && source::unraw(name) == "cfg_attr"
        && arguments.delimiter() == Delimiter::Parenthesis
    {
        let arguments: Vec<TokenTree> = arguments.stream().into_iter().collect();
        // The condition comes first; the attributes follow it.
        let mut arguments = arguments
            .split(|tree| is_punct(Some(tree), ','))
            .map(|argument| argument.iter().cloned().collect::<TokenStream>());
        let Some(condition) = arguments.next() else {
            return;
        };
        let condition = match outer {
            Some(outer) => all(outer.clone(), condition),
            None => condition,
        };
        for attribute in arguments {
            doc_lines(attribute, Some(&condition), holds, lines);
        }
        return;
    }
    let [
        TokenTree::Ident(doc),
        TokenTree::Punct(equals),
        TokenTree::Literal(literal),
    ] = inner.as_slice()
    else {
        return;
    };
    let Some(text) = source::string(literal).filter(|_| doc == "doc" && equals.as_char() == '=')
    else {
        return;
    };
    if outer.is_some_and(|condition| !holds(condition.clone())) {
        return;
    }
    // A literal on one line writes its line breaks as escapes.
    let (line, last) = (literal.span().start().line, literal.span().end().line);
    let parts: Vec<&str> = text.split('\n').collect();
    let starred = parts.len() > 1
        && parts[1..]
            .iter()
            .all(|part| part.trim().is_empty() || part.trim_start().starts_with('*'));
    for (offset, part) in parts.into_iter().enumerate() {
        let part = match part.trim_start().strip_prefix('*') {
            Some(rest) if starred && offset > 0 => rest,
            _ => part,
        };
        lines.push(((line + offset).min(last), part.to_string()));
    }
}

/// The condition `all(first, second)`.
fn all(first: TokenStream, second: TokenStream) -> TokenStream {
    let comma = TokenTree::from(Punct::new(',', Spacing::Alone));
    let both = first.into_iter().chain([comma]).chain(second).collect();
    let name = TokenTree::from(Ident::new("all", Span::call_site()));
    [name, Group::new(Delimiter::Parenthesis, both).into()]
        .into_iter()
        .collect()
}

/// The Rust code blocks among the fenced code blocks of the document
/// `lines`, with rustdoc's hidden lines, `# ` and `#`, shown. A block that
/// is not closed ends with the document.
fn code_blocks(lines: &[(usize, String)], found: &mut Vec<Lines>) {
    let mut open: Option<(char, usize, bool, Lines)> = None;
    for (line, text) in lines {
        let trimmed = text.trim_start();
        let fence = |marker: char| trimmed.chars().take_while(|c| *c == marker).count();
        match &mut open {
            None => {
                for marker in ['`', '~'] {
                    let length = fence(marker);
                    let info = &trimmed[length..];
                    if length >= 3 && !(marker == '`' && info.contains('`')) {
                        open = Some((marker, length, is_rust(info), Vec::new()));
                    }
                }
            }
            Some((marker, length, rust, block)) => {
                let closing = fence(*marker);
                if closing >= *length && trimmed[closing..].trim().is_empty() {
                    if *rust {
                        found.push(std::mem::take(block));
                    }
                    open = None;
                } else {
                    let shown = match trimmed {
                        "#" => "",
                        _ => trimmed.strip_prefix("# ").unwrap_or(trimmed),
                    };
                    let shown = shown
                        .strip_prefix("##")
                        .map_or(shown.to_string(), |rest| format!("#{rest}"));
                    block.push((*line, shown));
                }
            }
        }
    }
    if let Some((_, _, true, block)) = open {
        found.push(block);
    }
}

/// Whether rustdoc may run a fenced code block with the info string `info`
/// as a Rust test: it is not marked `custom`, nor `ignore` without an
/// `ignore-<target>` that runs it on other targets, and it has no tag
/// besides the classes and attributes in braces, as `{.class}`, or at least
/// one tag of Rust tests. rustdoc also reads the order of the tags, so some
/// blocks that it does not run, as `text,no_run`, count here.
fn is_rust(info: &str) -> bool {
    // Braces hold classes and attributes, not tags.
    let outside = info.split('{').enumerate().map(|(at, part)| {
        if at == 0 {
            part
        } else {
            part.split_once('}').map_or("", |(_, rest)| rest)
        }
    });
    let tags: Vec<&str> = outside
        .flat_map(|part| part.split(|c: char| c == ',' || c.is_whitespace()))
        .filter(|tag| !tag.is_empty())
        .collect();
    let rust_tag = |tag: &&str| {
        RUST_TAGS.contains(tag)
            || tag.starts_with("rust")
            || tag.starts_with("edition")
            || tag.starts_with("ignore-")
            || (tag.len() == 5
                && tag.starts_with('E')
                && tag[1..].bytes().all(|b| b.is_ascii_digit()))
    };
    let ignored = tags.contains(&"ignore") && !tags.iter().any(|tag| tag.starts_with("ignore-"));
    !ignored && !tags.contains(&"custom") && (tags.is_empty() || tags.iter().any(rust_tag))
}
