//! Control token discipline: non-test source files of `kosmo-controls`
//! read colours, spacings, font sizes and component metrics solely from
//! design tokens, never from literal `Color` constructors/constants
//! (`Color::opaque`, `Color::premultiplied`, `Color::TRANSPARENT`,
//! `Color::from_*`, `Color::rgba*`), `Fx::from_pixels` / `Fx::from_units`,
//! or direct reads of the global `TOKENS` constant.
//!
//! Comments, doc-comments (tokenized as `#[doc = "..."]` string literals)
//! and test-only items (`#[test]`, `#[cfg(test)]`, `#[cfg(all(test, ...))]`,
//! and modules declared exclusively from test-only items) are excluded.
//! Mixed predicates such as `#[cfg(any(test, unix))]` compile in non-test
//! builds and are therefore scanned fail-closed.

use std::collections::{BTreeMap, BTreeSet};

use proc_macro2::{Delimiter, Group, TokenStream, TokenTree};

use super::clock::{attribute_at, item_end};
use super::source::{self, is_punct, unraw};
use super::{CONTROLS, Index, Problems, resolve};
use crate::repo::{self, Tree};

/// A forbidden literal or global token-table use found in a control file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    /// Line number, counted from 1.
    pub line: usize,
    /// The matched form (e.g. `Color::opaque`, `Fx::from_pixels`, `TOKENS`).
    pub form: String,
}

/// Checks non-test source files under `kosmo-controls/src/`.
pub fn check(tree: &Tree, index: &Index, problems: &mut Problems) {
    let Some(place) = index.place(CONTROLS) else {
        return;
    };
    let src = format!("{}/src", place.krate.path);
    check_dir(tree, &src, problems);
}

/// Checks all non-test `.rs` files under `src_dir`.
fn check_dir(tree: &Tree, src_dir: &str, problems: &mut Problems) {
    struct FileRead {
        stream: TokenStream,
        tests: Vec<(usize, usize)>,
        brings_in: Vec<source::SourcePath>,
    }

    impl FileRead {
        fn in_test(&self, line: usize) -> bool {
            self.tests
                .iter()
                .any(|(first, last)| (*first..=*last).contains(&line))
        }
    }

    let mut reads: BTreeMap<String, FileRead> = BTreeMap::new();
    for (path, text) in tree
        .texts()
        .filter(|(path, _)| super::is_rust_under(path, src_dir))
    {
        let Ok(stream) = source::tokens(text) else {
            continue;
        };
        let brings_in = source::code_files(stream.clone(), super::stem(path));
        let mut tests = Vec::new();
        test_only_lines(stream.clone(), &mut tests);
        reads.insert(
            path.to_string(),
            FileRead {
                stream,
                tests,
                brings_in,
            },
        );
    }

    // Files declared or included exclusively from test-only items (e.g.
    // `#[cfg(test)] mod tests;`) are test-only modules.
    let mut non_test_targets: BTreeSet<String> = BTreeSet::new();
    let mut test_only_candidates: BTreeSet<String> = BTreeSet::new();
    for (path, read) in &reads {
        for found in &read.brings_in {
            let from_test = read.in_test(found.line);
            for candidate in &found.candidates {
                if let Ok(target) = resolve(tree, repo::parent(path), candidate)
                    && reads.contains_key(&target)
                {
                    if from_test {
                        test_only_candidates.insert(target);
                    } else {
                        non_test_targets.insert(target);
                    }
                }
            }
        }
    }
    let mut test_files: BTreeSet<String> = test_only_candidates
        .difference(&non_test_targets)
        .cloned()
        .collect();
    // Propagate test-only status transitively to submodules declared only
    // inside test-only files.
    let mut work: Vec<String> = test_files.iter().cloned().collect();
    while let Some(path) = work.pop() {
        let Some(read) = reads.get(&path) else {
            continue;
        };
        for found in &read.brings_in {
            for candidate in &found.candidates {
                if let Ok(target) = resolve(tree, repo::parent(&path), candidate)
                    && reads.contains_key(&target)
                    && !non_test_targets.contains(&target)
                    && test_files.insert(target.clone())
                {
                    work.push(target);
                }
            }
        }
    }

    for (path, read) in &reads {
        if test_files.contains(path) {
            continue;
        }
        for hit in scan_non_test(read.stream.clone()) {
            problems.insert(format!(
                "{path}:{}: forbidden `{}` in control source; basic controls must read colours and sizes from design tokens",
                hit.line, hit.form
            ));
        }
    }
}

/// Whether `attribute` guarantees the annotated item only compiles under
/// `#[test]` or a `#[cfg(...)]` predicate that requires `test` (fail-closed:
/// `#[cfg(any(test, unix))]` returns `false` because it compiles in non-test
/// builds).
fn is_test_only_attribute(attribute: &Group) -> bool {
    let inner: Vec<TokenTree> = attribute.stream().into_iter().collect();
    match inner.as_slice() {
        [TokenTree::Ident(test)] => unraw(test) == "test",
        [TokenTree::Ident(cfg), TokenTree::Group(condition)] => {
            unraw(cfg) == "cfg"
                && condition.delimiter() == Delimiter::Parenthesis
                && cfg_requires_test(condition.stream())
        }
        _ => false,
    }
}

/// Returns `true` only when the `cfg(...)` predicate cannot hold unless
/// `test` is enabled.
fn cfg_requires_test(condition: TokenStream) -> bool {
    let trees: Vec<TokenTree> = condition.into_iter().collect();
    match trees.as_slice() {
        [TokenTree::Ident(ident)] => unraw(ident) == "test",
        [TokenTree::Ident(op), TokenTree::Group(args)]
            if args.delimiter() == Delimiter::Parenthesis =>
        {
            let op_name = unraw(op);
            let inner: Vec<TokenTree> = args.stream().into_iter().collect();
            let parts: Vec<TokenStream> = inner
                .split(|tree| is_punct(Some(tree), ','))
                .filter(|part| !part.is_empty())
                .map(|part| part.iter().cloned().collect())
                .collect();
            match op_name.as_str() {
                "all" => parts.into_iter().any(cfg_requires_test),
                "any" => !parts.is_empty() && parts.into_iter().all(cfg_requires_test),
                _ => false,
            }
        }
        _ => false,
    }
}

/// The line ranges of strictly test-only items in `stream`.
fn test_only_lines(stream: TokenStream, found: &mut Vec<(usize, usize)>) {
    let trees: Vec<TokenTree> = stream.into_iter().collect();
    let mut at = 0;
    while at < trees.len() {
        if let Some((attribute, after)) = attribute_at(&trees, at)
            && is_test_only_attribute(attribute)
        {
            let first = trees[at].span().start().line;
            if is_punct(trees.get(at + 1), '!') {
                let last = trees.last().map_or(first, |tree| tree.span().end().line);
                found.push((trees[0].span().start().line, last));
                return;
            }
            let end = item_end(&trees, after);
            found.push((first, trees[end].span().end().line));
            at = end + 1;
            continue;
        }
        if let TokenTree::Group(group) = &trees[at] {
            test_only_lines(group.stream(), found);
        }
        at += 1;
    }
}

/// Local aliases of `Color` and `Fx` collected from `use ... as ...` and
/// `type ... = ...` declarations in non-test code.
struct Aliases {
    color: BTreeSet<String>,
    fx: BTreeSet<String>,
}

impl Aliases {
    fn collect(stream: TokenStream) -> Aliases {
        let mut color = BTreeSet::from(["Color".to_string()]);
        let mut fx = BTreeSet::from(["Fx".to_string()]);
        // Fixed-point loop catches chained aliases such as `type A = Fx; type B = A;`.
        loop {
            let before = color.len() + fx.len();
            collect_aliases_in(stream.clone(), &mut color, &mut fx);
            if color.len() + fx.len() == before {
                break;
            }
        }
        Aliases { color, fx }
    }
}

fn collect_aliases_in(
    stream: TokenStream,
    color: &mut BTreeSet<String>,
    fx: &mut BTreeSet<String>,
) {
    let trees: Vec<TokenTree> = stream.into_iter().collect();
    let mut at = 0;
    while at < trees.len() {
        if let Some((attribute, after)) = attribute_at(&trees, at)
            && is_test_only_attribute(attribute)
        {
            if is_punct(trees.get(at + 1), '!') {
                return;
            }
            at = item_end(&trees, after) + 1;
            continue;
        }
        match &trees[at] {
            TokenTree::Ident(ident) if unraw(ident) == "use" => {
                let end = find_semicolon(&trees, at + 1);
                collect_use_aliases(&trees[at + 1..end], color, fx);
                at = (end + 1).min(trees.len());
                continue;
            }
            TokenTree::Ident(ident) if unraw(ident) == "type" => {
                let end = find_semicolon(&trees, at + 1);
                collect_type_alias(&trees[at + 1..end], color, fx);
                at = (end + 1).min(trees.len());
                continue;
            }
            TokenTree::Group(group) => collect_aliases_in(group.stream(), color, fx),
            _ => {}
        }
        at += 1;
    }
}

fn find_semicolon(trees: &[TokenTree], start: usize) -> usize {
    for (idx, tree) in trees.iter().enumerate().skip(start) {
        if is_punct(Some(tree), ';') {
            return idx;
        }
    }
    trees.len()
}

fn collect_use_aliases(
    trees: &[TokenTree],
    color: &mut BTreeSet<String>,
    fx: &mut BTreeSet<String>,
) {
    for (at, tree) in trees.iter().enumerate() {
        match tree {
            TokenTree::Ident(kw) if unraw(kw) == "as" => {
                if let (Some(TokenTree::Ident(src)), Some(TokenTree::Ident(dst))) = (
                    at.checked_sub(1).and_then(|i| trees.get(i)),
                    trees.get(at + 1),
                ) {
                    let src_name = unraw(src);
                    let dst_name = unraw(dst);
                    if color.contains(&src_name) {
                        color.insert(dst_name.clone());
                    }
                    if fx.contains(&src_name) {
                        fx.insert(dst_name);
                    }
                }
            }
            TokenTree::Group(group) => {
                let inner: Vec<TokenTree> = group.stream().into_iter().collect();
                collect_use_aliases(&inner, color, fx);
            }
            _ => {}
        }
    }
}

fn collect_type_alias(
    trees: &[TokenTree],
    color: &mut BTreeSet<String>,
    fx: &mut BTreeSet<String>,
) {
    let Some(TokenTree::Ident(dst)) = trees.first() else {
        return;
    };
    let Some(eq) = trees.iter().position(|t| is_punct(Some(t), '=')) else {
        return;
    };
    let rhs = &trees[eq + 1..];
    // Extract the final identifier of a plain path like `kosmo_types::Fx` or `Color`.
    let Some(TokenTree::Ident(last)) = rhs.last() else {
        return;
    };
    let src_name = unraw(last);
    let dst_name = unraw(dst);
    if color.contains(&src_name) {
        color.insert(dst_name.clone());
    }
    if fx.contains(&src_name) {
        fx.insert(dst_name);
    }
}

fn is_forbidden_color_member(member: &str) -> bool {
    member == "opaque"
        || member == "premultiplied"
        || member == "TRANSPARENT"
        || member.starts_with("from_")
        || member.starts_with("rgba")
}

fn is_forbidden_fx_member(member: &str) -> bool {
    member == "from_pixels" || member == "from_units"
}

/// Scans `stream` for forbidden literal constructors/constants and direct
/// `TOKENS` reads, skipping only strictly test-only items (`#[test]`,
/// `#[cfg(test)]`, `#[cfg(all(test, ...))]`, inner `#![cfg(test)]`).
pub fn scan_non_test(stream: TokenStream) -> Vec<Hit> {
    let aliases = Aliases::collect(stream.clone());
    let mut hits = Vec::new();
    scan(stream, &aliases, &mut hits);
    hits
}

/// Finds the matching `>` for an opening `<` at `open`, returning its index.
fn find_closing_angle(trees: &[TokenTree], open: usize) -> Option<usize> {
    let mut depth = 0_usize;
    for (idx, tree) in trees.iter().enumerate().skip(open) {
        match tree {
            TokenTree::Punct(p) if p.as_char() == '<' => depth += 1,
            TokenTree::Punct(p) if p.as_char() == '>' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(idx);
                }
            }
            _ => {}
        }
    }
    None
}

/// Returns the terminal type identifier inside `< ... >` (before any `as`),
/// e.g. `Color` for `<kosmo_render::Color>` or `<Color as Trait>`.
fn qualified_type_ident(inside: &[TokenTree]) -> Option<String> {
    let end = inside
        .iter()
        .position(|t| matches!(t, TokenTree::Ident(id) if unraw(id) == "as"))
        .unwrap_or(inside.len());
    match inside[..end].last() {
        Some(TokenTree::Ident(ident)) => Some(unraw(ident)),
        _ => None,
    }
}

fn scan(stream: TokenStream, aliases: &Aliases, hits: &mut Vec<Hit>) {
    let trees: Vec<TokenTree> = stream.into_iter().collect();
    let mut at = 0;
    while at < trees.len() {
        if let Some((attribute, after)) = attribute_at(&trees, at)
            && is_test_only_attribute(attribute)
        {
            if is_punct(trees.get(at + 1), '!') {
                return;
            }
            at = item_end(&trees, after) + 1;
            continue;
        }
        match &trees[at] {
            TokenTree::Punct(p) if p.as_char() == '<' => {
                if let Some(close) = find_closing_angle(&trees, at)
                    && is_punct(trees.get(close + 1), ':')
                    && is_punct(trees.get(close + 2), ':')
                    && let Some(TokenTree::Ident(method)) = trees.get(close + 3)
                    && let Some(ty) = qualified_type_ident(&trees[at + 1..close])
                {
                    let member = unraw(method);
                    if (aliases.color.contains(&ty) && is_forbidden_color_member(&member))
                        || (aliases.fx.contains(&ty) && is_forbidden_fx_member(&member))
                    {
                        hits.push(Hit {
                            line: p.span().start().line,
                            form: format!("<{ty}>::{member}"),
                        });
                        at = close + 4;
                        continue;
                    }
                }
            }
            TokenTree::Ident(ident) => {
                let name = unraw(ident);
                if name == "TOKENS" {
                    hits.push(Hit {
                        line: ident.span().start().line,
                        form: "TOKENS".to_string(),
                    });
                } else if (aliases.color.contains(&name) || aliases.fx.contains(&name))
                    && is_punct(trees.get(at + 1), ':')
                    && is_punct(trees.get(at + 2), ':')
                    && let Some(TokenTree::Ident(method)) = trees.get(at + 3)
                {
                    let member = unraw(method);
                    let forbidden = (aliases.color.contains(&name)
                        && is_forbidden_color_member(&member))
                        || (aliases.fx.contains(&name) && is_forbidden_fx_member(&member));
                    if forbidden {
                        hits.push(Hit {
                            line: ident.span().start().line,
                            form: format!("{name}::{member}"),
                        });
                        at += 4;
                        continue;
                    }
                }
            }
            TokenTree::Group(group) => scan(group.stream(), aliases, hits),
            _ => {}
        }
        at += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scan_str(src: &str) -> Vec<(usize, String)> {
        let stream = source::tokens(src).unwrap();
        scan_non_test(stream)
            .into_iter()
            .map(|hit| (hit.line, hit.form))
            .collect()
    }

    #[test]
    fn negative_synthetic_control_literals_and_global_tokens_fail_check() {
        let bad = r#"
use kosmo_render::Color;
use kosmo_types::Fx;
use kosmo_ui::TOKENS;

pub fn draw_bad() {
    let _c1 = Color::opaque(1, 2, 3);
    let _c2 = Color::premultiplied(1, 2, 3, 255);
    let _c3 = Color::TRANSPARENT;
    let _c4 = Color::from_bytes([1, 2, 3, 255]);
    let _c5 = Color::rgba8(1, 2, 3, 255);
    let _x1 = Fx::from_pixels(12);
    let _x2 = Fx::from_units(64);
    let _t = TOKENS.space_m;
}
"#;
        let hits = scan_str(bad);
        assert_eq!(
            hits,
            vec![
                (4, "TOKENS".to_string()),
                (7, "Color::opaque".to_string()),
                (8, "Color::premultiplied".to_string()),
                (9, "Color::TRANSPARENT".to_string()),
                (10, "Color::from_bytes".to_string()),
                (11, "Color::rgba8".to_string()),
                (12, "Fx::from_pixels".to_string()),
                (13, "Fx::from_units".to_string()),
                (14, "TOKENS".to_string()),
            ]
        );
    }

    #[test]
    fn negative_import_renames_type_aliases_qualified_paths_and_any_cfg_are_caught() {
        let bad = r#"
use kosmo_render::{Color as C};
use kosmo_types::Fx as Length;
type Px = Length;

pub fn aliased() {
    let _a = C::opaque(1, 2, 3);
    let _b = Px::from_pixels(12);
    let _c = <kosmo_render::Color>::premultiplied(1, 2, 3, 255);
    let _d = <Fx>::from_units(64);
}

#[cfg(any(test, unix))]
pub fn compiled_in_prod_on_unix() {
    let _e = Color::opaque(9, 9, 9);
}
"#;
        let hits = scan_str(bad);
        assert_eq!(
            hits,
            vec![
                (7, "C::opaque".to_string()),
                (8, "Px::from_pixels".to_string()),
                (9, "<Color>::premultiplied".to_string()),
                (10, "<Fx>::from_units".to_string()),
                (15, "Color::opaque".to_string()),
            ]
        );
    }

    #[test]
    fn comments_doc_comments_and_cfg_test_modules_are_excluded() {
        let ok = r#"
//! Doc comment mentioning Color::opaque(1, 2, 3), Fx::from_pixels(12) and TOKENS.
// Line comment: Color::opaque(1, 2, 3) Fx::from_units(64) TOKENS
/* Block comment: Color::premultiplied(0, 0, 0, 0) Fx::from_pixels(8) */

/// Example:
/// ```
/// let _ = Fx::from_units(1920);
/// let _ = TOKENS;
/// ```
pub fn draw_ok() {
    let _ = "Color::opaque(1, 2, 3) Fx::from_pixels(12) TOKENS";
}

#[cfg(all(test, unix))]
fn unix_test_helper() {
    let _ = Color::opaque(1, 2, 3);
}

#[cfg(test)]
mod tests {
    #[test]
    fn helper() {
        let _ = Color::opaque(1, 2, 3);
        let _ = Color::premultiplied(1, 2, 3, 255);
        let _ = Fx::from_pixels(12);
        let _ = TOKENS;
    }
}
"#;
        assert_eq!(scan_str(ok), Vec::<(usize, String)>::new());
    }

    #[test]
    fn check_dir_rejects_control_file_with_literal_color_and_pixels() {
        let tree = Tree::from_files(&[
            (
                "framework/controls/src/lib.rs",
                "mod bad;\n#[cfg(test)]\nmod unit_tests;\n",
            ),
            (
                "framework/controls/src/bad.rs",
                "pub fn f() { let _ = (Color::opaque(1, 2, 3), Fx::from_pixels(12)); }\n",
            ),
            (
                "framework/controls/src/unit_tests.rs",
                "fn t() { let _ = (Color::opaque(1, 2, 3), Fx::from_pixels(12), TOKENS); }\n",
            ),
        ]);
        let mut problems = Problems::new();
        check_dir(&tree, "framework/controls/src", &mut problems);
        let lines: Vec<String> = problems.into_iter().collect();
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(lines[0].contains("framework/controls/src/bad.rs:1"));
        assert!(lines[0].contains("Color::opaque"));
        assert!(lines[1].contains("framework/controls/src/bad.rs:1"));
        assert!(lines[1].contains("Fx::from_pixels"));
    }
}
