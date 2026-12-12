//! Control token discipline: non-test source files of `kosmo-controls`
//! read colours, spacings, font sizes and component metrics solely from
//! design tokens, never from literal `Color::opaque` / `Color::from_*` /
//! `Color::rgba*`, `Fx::from_pixels` / `Fx::from_units`, or direct reads
//! of the global `TOKENS` constant.
//!
//! Comments, doc-comments (tokenized as `#[doc = "..."]` string literals)
//! and test items (`#[test]`, `#[cfg(test)]`, and modules declared only
//! from test items) are excluded.

use std::collections::{BTreeMap, BTreeSet};

use proc_macro2::{TokenStream, TokenTree};

use super::clock::{attribute_at, is_test_attribute, item_end, test_lines};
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
        test_lines(stream.clone(), &mut tests);
        reads.insert(
            path.to_string(),
            FileRead {
                stream,
                tests,
                brings_in,
            },
        );
    }

    // Files declared or included exclusively from test items (e.g.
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

/// Scans `stream` for forbidden literal constructors and direct `TOKENS`
/// reads, skipping any item marked with a test attribute (`#[test]`,
/// `#[cfg(test)]`, etc.) or inner `#![cfg(test)]`.
pub fn scan_non_test(stream: TokenStream) -> Vec<Hit> {
    let mut hits = Vec::new();
    scan(stream, &mut hits);
    hits
}

fn scan(stream: TokenStream, hits: &mut Vec<Hit>) {
    let trees: Vec<TokenTree> = stream.into_iter().collect();
    let mut at = 0;
    while at < trees.len() {
        if let Some((attribute, after)) = attribute_at(&trees, at)
            && is_test_attribute(attribute)
        {
            if is_punct(trees.get(at + 1), '!') {
                // Inner `#![cfg(test)]` makes the entire stream test code.
                return;
            }
            at = item_end(&trees, after) + 1;
            continue;
        }
        match &trees[at] {
            TokenTree::Ident(ident) => {
                let name = unraw(ident);
                if name == "TOKENS" {
                    hits.push(Hit {
                        line: ident.span().start().line,
                        form: "TOKENS".to_string(),
                    });
                } else if (name == "Color" || name == "Fx")
                    && is_punct(trees.get(at + 1), ':')
                    && is_punct(trees.get(at + 2), ':')
                    && let Some(TokenTree::Ident(method)) = trees.get(at + 3)
                {
                    let method_name = unraw(method);
                    let forbidden = if name == "Color" {
                        method_name == "opaque"
                            || method_name.starts_with("from_")
                            || method_name.starts_with("rgba")
                    } else {
                        method_name == "from_pixels" || method_name == "from_units"
                    };
                    if forbidden {
                        hits.push(Hit {
                            line: ident.span().start().line,
                            form: format!("{name}::{method_name}"),
                        });
                        at += 4;
                        continue;
                    }
                }
            }
            TokenTree::Group(group) => scan(group.stream(), hits),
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
    let _c2 = Color::from_bytes([1, 2, 3, 255]);
    let _c3 = Color::rgba8(1, 2, 3, 255);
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
                (8, "Color::from_bytes".to_string()),
                (9, "Color::rgba8".to_string()),
                (10, "Fx::from_pixels".to_string()),
                (11, "Fx::from_units".to_string()),
                (12, "TOKENS".to_string()),
            ]
        );
    }

    #[test]
    fn comments_doc_comments_and_cfg_test_modules_are_excluded() {
        let ok = r#"
//! Doc comment mentioning Color::opaque(1, 2, 3), Fx::from_pixels(12) and TOKENS.
// Line comment: Color::opaque(1, 2, 3) Fx::from_units(64) TOKENS
/* Block comment: Color::from_bytes([0; 4]) Fx::from_pixels(8) */

/// Example:
/// ```
/// let _ = Fx::from_units(1920);
/// let _ = TOKENS;
/// ```
pub fn draw_ok() {
    let _ = "Color::opaque(1, 2, 3) Fx::from_pixels(12) TOKENS";
}

#[cfg(test)]
mod tests {
    #[test]
    fn helper() {
        let _ = Color::opaque(1, 2, 3);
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
