//! The counts in two pages of the documentation, compared with what the
//! sources and the manifests of the goldens hold: the basic controls and the
//! goldens in the page on controls, and the conformance requirements and the
//! support of the display server backend in the page on the platform
//! interface.
//!
//! A page states each count once, in digits and in the sentence that a
//! comparison here looks for. A sentence, table, section, constant or file
//! that is missing is a problem, never a reason to skip the comparison. A
//! count that a page states a second time in other words is left to review.

use std::collections::BTreeSet;

use crate::golden::{Goldens, SETS};
use crate::repo::{self, Tree};

const CONTROLS_PAGE: &str = "docs/features/framework/controls.md";
const PLATFORM_PAGE: &str = "docs/features/framework/platform-interface.md";

/// The directory of the crate of the basic controls.
const CONTROLS: &str = "framework/controls";

/// The conformance suite, which holds the number of requirements.
const SUITE: &str = "framework/testkit/src/conformance.rs";

/// The suite on the display server backend, which holds the capabilities
/// and the requirements that this backend claims.
const DISPLAY_SUITE: &str = "framework/backend-display/tests/conformance.rs";

/// What stands before the flags of the display server backend in the page on
/// the platform interface.
const SUPPORT: &str = "under `DISPLAY_SUPPORT` (";

// What the pages say.

/// `page` with every run of white space as one space, so that a sentence is
/// found wherever its lines break.
fn flat(page: &str) -> String {
    page.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The number that `page` states between `before` and `after`, which it must
/// do exactly once.
fn stated(page: &str, before: &str, after: &str) -> Result<usize, String> {
    let page = flat(page);
    let numbers: Vec<&str> = page
        .match_indices(after)
        .filter_map(|(at, _)| {
            let head = &page[..at];
            let rest = head.trim_end_matches(|c: char| c.is_ascii_digit());
            let number = &head[rest.len()..];
            (!number.is_empty() && rest.ends_with(before)).then_some(number)
        })
        .collect();
    match numbers.as_slice() {
        [number] => number
            .parse::<usize>()
            .map_err(|error| format!("cannot read the number {number}: {error}")),
        _ => Err(format!(
            "`{before}<number>{after}` is stated {} times instead of once",
            numbers.len()
        )),
    }
}

/// The lines, without code blocks, of the section of `page` with the
/// second-level heading `title`.
fn section<'a>(page: &'a str, title: &str) -> Result<Vec<&'a str>, String> {
    let heading = format!("## {title}");
    let mut lines = super::lines(page)
        .into_iter()
        .filter(|line| !line.code)
        .map(|line| line.text);
    if !lines.any(|line| line == heading) {
        return Err(format!("there is no section `{heading}`"));
    }
    Ok(lines.take_while(|line| !line.starts_with("## ")).collect())
}

/// The first column of the table in `lines` whose header starts with the
/// column `header`, each cell without its backticks.
fn first_column<'a>(lines: &[&'a str], header: &str) -> Result<Vec<&'a str>, String> {
    let start = format!("| {header} |");
    let Some(at) = lines.iter().position(|line| line.starts_with(&start)) else {
        return Err(format!("there is no table with the header `{start}`"));
    };
    // The header and the line below it are no rows.
    Ok(lines[at..]
        .iter()
        .take_while(|line| line.starts_with('|'))
        .skip(2)
        .filter_map(|line| line.split('|').nth(1))
        .map(|cell| cell.trim().trim_matches('`'))
        .collect())
}

/// The numbers of the items of the numbered list in `lines`, without those
/// of lists inside an item.
fn item_numbers(lines: &[&str]) -> Vec<usize> {
    lines
        .iter()
        .filter_map(|line| line.split_once(". ")?.0.parse::<usize>().ok())
        .collect()
}

/// The flags that `page` states in the parentheses after "under
/// `DISPLAY_SUPPORT`", which it must do exactly once: only code spans
/// `<name>: true` or `<name>: false`, in order, with `, ` between them.
fn stated_flags(page: &str) -> Result<Vec<(String, bool)>, String> {
    let page = flat(page);
    let lists: Vec<&str> = page.split(SUPPORT).skip(1).collect();
    let [list] = lists.as_slice() else {
        return Err(format!(
            "`{SUPPORT}` is stated {} times instead of once",
            lists.len()
        ));
    };
    let list = list.split_once(')').map_or(*list, |(flags, _)| flags);
    list.split(", ")
        .map(|flag| {
            let span = flag.strip_prefix('`').and_then(|it| it.strip_suffix('`'));
            let (name, value) = span.and_then(|it| it.split_once(": "))?;
            Some((name.to_string(), value.parse::<bool>().ok()?))
        })
        .collect::<Option<_>>()
        .ok_or_else(|| format!("`{list}` is no list of flags"))
}

// The comparisons: the problems of a page, given what the sources hold.

/// Adds a problem to `problems` unless `page` states `held` between `before`
/// and `after`.
fn compare(page: &str, before: &str, after: &str, held: usize, problems: &mut Vec<String>) {
    match stated(page, before, after) {
        Ok(number) if number == held => {}
        Ok(number) => problems.push(format!(
            "`{before}{number}{after}` is stated, but there are {held}"
        )),
        Err(problem) => problems.push(problem),
    }
}

/// The page on controls against the basic controls that `controls` names.
fn control_problems(page: &str, controls: &BTreeSet<String>) -> Vec<String> {
    let mut problems = Vec::new();
    compare(page, "", " basic controls", controls.len(), &mut problems);
    match section(page, "Basic controls").and_then(|lines| first_column(&lines, "Control")) {
        Ok(rows) => {
            let mut listed = BTreeSet::new();
            for row in rows {
                if !listed.insert(row.to_string()) {
                    problems.push(format!("the table lists `{row}` twice"));
                }
            }
            for control in controls.difference(&listed) {
                problems.push(format!("the table does not list the control `{control}`"));
            }
            for row in listed.difference(controls) {
                problems.push(format!("the table lists `{row}`, which is no control"));
            }
        }
        Err(problem) => problems.push(problem),
    }
    problems
}

/// The page on controls against the number `own` of goldens of the basic
/// controls and the number `all` of goldens of every crate.
fn golden_problems(page: &str, own: usize, all: usize) -> Vec<String> {
    let mut problems = Vec::new();
    let after = format!(" goldens in `{CONTROLS}/tests/golden/MANIFEST`");
    compare(page, "", &after, own, &mut problems);
    let after = " goldens across the repository";
    compare(page, "", after, all, &mut problems);
    problems
}

/// The page on the platform interface against the number of requirements of
/// the conformance suite.
fn requirement_problems(page: &str, requirements: usize) -> Vec<String> {
    let mut problems = Vec::new();
    let after = " numbered requirements";
    compare(page, "states ", after, requirements, &mut problems);
    match section(page, "Numbered requirements") {
        Ok(lines) => {
            let numbers = item_numbers(&lines);
            if !numbers.iter().copied().eq(1..=requirements) {
                problems.push(format!(
                    "the requirements have the numbers {numbers:?} instead of 1 to {requirements}"
                ));
            }
        }
        Err(problem) => problems.push(problem),
    }
    problems
}

/// The page on the platform interface against the capabilities `flags` and
/// the `requirements` that the display server backend claims.
fn support_problems(page: &str, flags: &[(String, bool)], requirements: &[usize]) -> Vec<String> {
    let mut problems = Vec::new();
    match stated(page, "passes requirements `1..=", &format!("` {SUPPORT}")) {
        Ok(last) if requirements.iter().copied().eq(1..=last) => {}
        Ok(last) => problems.push(format!(
            "the requirements `1..={last}` are stated, but the backend claims {requirements:?}"
        )),
        Err(problem) => problems.push(problem),
    }
    match stated_flags(page) {
        Ok(stated) if stated == flags => {}
        Ok(stated) => problems.push(format!(
            "the flags {stated:?} are stated, but the backend has {flags:?}"
        )),
        Err(problem) => problems.push(problem),
    }
    problems
}

// What the sources hold.

fn text<'a>(tree: &'a Tree, path: &str) -> Result<&'a str, String> {
    tree.text(path)
        .ok_or_else(|| format!("{path} is not a tracked text file"))
}

fn parse(tree: &Tree, path: &str) -> Result<syn::File, String> {
    syn::parse_file(text(tree, path)?).map_err(|error| format!("cannot parse {path}: {error}"))
}

/// The types for which the crate at `dir` implements `Control` outside
/// `#[cfg(test)]`, as the sources write it: what a macro expands to is not
/// found, and a module lies in the file that has its name.
fn controls(tree: &Tree, dir: &str) -> Result<BTreeSet<String>, String> {
    let mut found = BTreeSet::new();
    let src = format!("{dir}/src");
    let root = parse(tree, &format!("{src}/lib.rs"))?;
    add_controls(tree, &root.items, &src, &mut found)?;
    Ok(found)
}

/// Adds the controls among `items`, the items of a module whose own modules
/// have their files in `dir`, and those of its modules.
fn add_controls(
    tree: &Tree,
    items: &[syn::Item],
    dir: &str,
    found: &mut BTreeSet<String>,
) -> Result<(), String> {
    for item in items {
        match item {
            syn::Item::Impl(item) if !is_test(&item.attrs) => {
                let Some((path, _)) = &item.trait_ else {
                    continue;
                };
                if path.segments.last().is_none_or(|it| it.ident != "Control") {
                    continue;
                }
                let name = match &*item.self_ty {
                    syn::Type::Path(control) => control.path.segments.last(),
                    _ => None,
                };
                let Some(name) = name else {
                    return Err(format!(
                        "cannot name a type that implements `Control` in {dir}"
                    ));
                };
                found.insert(name.ident.to_string());
            }
            syn::Item::Mod(module) if !is_test(&module.attrs) => {
                let dir = format!("{dir}/{}", module.ident);
                if let Some((_, items)) = &module.content {
                    add_controls(tree, items, &dir, found)?;
                } else {
                    let files = [format!("{dir}.rs"), format!("{dir}/mod.rs")];
                    let Some(file) = files.iter().find(|file| tree.exists(file)) else {
                        return Err(format!("the module {dir} has no file"));
                    };
                    add_controls(tree, &parse(tree, file)?.items, &dir, found)?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// Whether `#[cfg(test)]` is one of `attrs`.
fn is_test(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|attr| {
        attr.path().is_ident("cfg")
            && attr
                .parse_args::<syn::Path>()
                .is_ok_and(|condition| condition.is_ident("test"))
    })
}

/// How many goldens the manifest of `set` lists.
fn goldens(tree: &Tree, set: &Goldens) -> Result<usize, String> {
    let manifest = format!("{}/MANIFEST", set.golden_dir());
    Ok(text(tree, &manifest)?
        .lines()
        .filter(|line| !line.is_empty())
        .count())
}

/// The value of the constant `name` at the top level of `file`.
fn constant<'a>(file: &'a syn::File, name: &str) -> Result<&'a syn::Expr, String> {
    file.items
        .iter()
        .find_map(|item| match item {
            syn::Item::Const(item) if item.ident == name => Some(&*item.expr),
            _ => None,
        })
        .ok_or_else(|| format!("there is no constant `{name}`"))
}

fn integer(value: &syn::Expr) -> Result<usize, String> {
    match value {
        syn::Expr::Lit(syn::ExprLit {
            lit: syn::Lit::Int(value),
            ..
        }) => value
            .base10_parse::<usize>()
            .map_err(|error| error.to_string()),
        _ => Err("a number is not written as a literal".to_string()),
    }
}

/// The numbers of a reference to an array of literals.
fn integers(value: &syn::Expr) -> Result<Vec<usize>, String> {
    if let syn::Expr::Reference(reference) = value
        && let syn::Expr::Array(array) = &*reference.expr
    {
        array.elems.iter().map(integer).collect()
    } else {
        Err("a list of numbers is not a reference to an array".to_string())
    }
}

/// The names and values of the fields of a structure of `bool` literals.
fn flags(value: &syn::Expr) -> Result<Vec<(String, bool)>, String> {
    let syn::Expr::Struct(value) = value else {
        return Err("the flags are not written as a structure".to_string());
    };
    if value.dot2_token.is_some() {
        return Err("the flags leave out fields".to_string());
    }
    value
        .fields
        .iter()
        .map(|field| match (&field.member, &field.expr) {
            (
                syn::Member::Named(name),
                syn::Expr::Lit(syn::ExprLit {
                    lit: syn::Lit::Bool(value),
                    ..
                }),
            ) => Ok((name.to_string(), value.value)),
            _ => Err("a flag is not a named field with a literal".to_string()),
        })
        .collect()
}

// This repository.

const NONE: [&str; 0] = [];

#[test]
fn the_page_on_controls_lists_and_counts_the_basic_controls() {
    let tree = Tree::load(&repo::root()).unwrap();
    let page = text(&tree, CONTROLS_PAGE).unwrap();
    let controls = controls(&tree, CONTROLS).unwrap();
    assert_eq!(control_problems(page, &controls), NONE);
}

#[test]
fn the_page_on_controls_counts_the_goldens() {
    let tree = Tree::load(&repo::root()).unwrap();
    let page = text(&tree, CONTROLS_PAGE).unwrap();
    let mut own = None;
    let mut all = 0;
    for set in SETS {
        let listed = goldens(&tree, &set).unwrap();
        all += listed;
        if set.dir == CONTROLS {
            own = Some(listed);
        }
    }
    assert_eq!(golden_problems(page, own.unwrap(), all), NONE);
}

#[test]
fn the_page_on_the_platform_interface_counts_the_requirements() {
    let tree = Tree::load(&repo::root()).unwrap();
    let page = text(&tree, PLATFORM_PAGE).unwrap();
    let suite = parse(&tree, SUITE).unwrap();
    let requirements = integer(constant(&suite, "REQUIREMENTS").unwrap()).unwrap();
    assert_eq!(requirement_problems(page, requirements), NONE);
}

#[test]
fn the_page_on_the_platform_interface_states_the_support_of_the_display_backend() {
    let tree = Tree::load(&repo::root()).unwrap();
    let page = text(&tree, PLATFORM_PAGE).unwrap();
    let suite = parse(&tree, DISPLAY_SUITE).unwrap();
    let flags = flags(constant(&suite, "DISPLAY_SUPPORT").unwrap()).unwrap();
    let requirements = integers(constant(&suite, "DISPLAY_REQUIREMENTS").unwrap()).unwrap();
    assert_eq!(support_problems(page, &flags, &requirements), NONE);
}

// Pages that differ from the sources.

/// A page that states 2 basic controls, `Button` and `Label`, 3 goldens of
/// theirs and 7 of all crates.
const CONTROLS_EXAMPLE: &str = "\
# Controls

The crate holds the 2 basic
controls.

## Basic controls

| Control | Value |
| --- | --- |
| `Button` | `Button::new(label)` |
| `Label` | `Label::new(text)` |

## Goldens

There are 3 goldens in
`framework/controls/tests/golden/MANIFEST`, of 7 goldens across the
repository.
";

/// A page that states 2 requirements, both of which the display server
/// backend passes with one flag set and one not.
const PLATFORM_EXAMPLE: &str = "\
# Platform interface

## Numbered requirements

The suite states 2 numbered requirements:

1. The first, with the steps
   1. of a list of its own.
2. The second.

The backend passes requirements `1..=2` under `DISPLAY_SUPPORT`
(`clipboard: true`, `overlay_role:
false`). A key may be `synthetic: true`.

## Bounds

1. No requirement.
";

/// `page` with `old`, which it holds once, replaced by `new`.
fn with(page: &str, old: &str, new: &str) -> String {
    assert_eq!(page.matches(old).count(), 1, "{old}");
    page.replace(old, new)
}

fn names(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|name| name.to_string()).collect()
}

fn example_flags() -> Vec<(String, bool)> {
    vec![
        ("clipboard".to_string(), true),
        ("overlay_role".to_string(), false),
    ]
}

#[test]
fn pages_that_agree_with_the_sources_have_no_problems() {
    let controls = names(&["Button", "Label"]);
    assert_eq!(control_problems(CONTROLS_EXAMPLE, &controls), NONE);
    assert_eq!(golden_problems(CONTROLS_EXAMPLE, 3, 7), NONE);
    assert_eq!(requirement_problems(PLATFORM_EXAMPLE, 2), NONE);
    assert_eq!(
        support_problems(PLATFORM_EXAMPLE, &example_flags(), &[1, 2]),
        NONE
    );
}

#[test]
fn rejects_a_wrong_number_of_controls() {
    let page = with(CONTROLS_EXAMPLE, "the 2 basic", "the 16 basic");
    assert_eq!(
        control_problems(&page, &names(&["Button", "Label"])),
        ["`16 basic controls` is stated, but there are 2"]
    );
}

#[test]
fn rejects_a_table_without_a_control() {
    let page = with(CONTROLS_EXAMPLE, "| `Label` | `Label::new(text)` |\n", "");
    assert_eq!(
        control_problems(&page, &names(&["Button", "Label"])),
        ["the table does not list the control `Label`"]
    );
}

#[test]
fn rejects_a_table_with_another_control_or_one_twice() {
    let row = "| `Label` | `Label::new(text)` |\n";
    let more = format!("{row}| `Slider` | None |\n| `Button` | None |\n");
    let page = with(CONTROLS_EXAMPLE, row, &more);
    assert_eq!(
        control_problems(&page, &names(&["Button", "Label"])),
        [
            "the table lists `Button` twice",
            "the table lists `Slider`, which is no control",
        ]
    );
}

#[test]
fn rejects_a_page_without_the_sentence_section_or_table_of_the_controls() {
    let controls = names(&["Button", "Label"]);
    let sentence = "`<number> basic controls` is stated 0 times instead of once";
    let page = with(CONTROLS_EXAMPLE, "the 2 basic", "the two basic");
    assert_eq!(control_problems(&page, &controls), [sentence]);
    let page = with(CONTROLS_EXAMPLE, "## Basic controls", "## The controls");
    assert_eq!(
        control_problems(&page, &controls),
        ["there is no section `## Basic controls`"]
    );
    let page = with(CONTROLS_EXAMPLE, "| Control |", "| Name |");
    assert_eq!(
        control_problems(&page, &controls),
        ["there is no table with the header `| Control |`"]
    );
}

#[test]
fn rejects_a_number_that_is_stated_twice() {
    let page = format!("{CONTROLS_EXAMPLE}\nThese are the 2 basic controls.\n");
    assert_eq!(
        control_problems(&page, &names(&["Button", "Label"])),
        ["`<number> basic controls` is stated 2 times instead of once"]
    );
}

#[test]
fn rejects_wrong_or_missing_numbers_of_goldens() {
    assert_eq!(
        golden_problems(CONTROLS_EXAMPLE, 4, 8),
        [
            "`3 goldens in `framework/controls/tests/golden/MANIFEST`` is stated, but there are 4",
            "`7 goldens across the repository` is stated, but there are 8",
        ]
    );
    let page = with(CONTROLS_EXAMPLE, "of 7 goldens", "of all goldens");
    assert_eq!(
        golden_problems(&page, 3, 7),
        ["`<number> goldens across the repository` is stated 0 times instead of once"]
    );
}

#[test]
fn rejects_a_wrong_or_missing_number_of_requirements() {
    assert_eq!(
        requirement_problems(PLATFORM_EXAMPLE, 3),
        [
            "`states 2 numbered requirements` is stated, but there are 3",
            "the requirements have the numbers [1, 2] instead of 1 to 3",
        ]
    );
    let page = with(PLATFORM_EXAMPLE, "states 2 numbered", "states numbered");
    assert_eq!(
        requirement_problems(&page, 2),
        ["`states <number> numbered requirements` is stated 0 times instead of once"]
    );
}

#[test]
fn rejects_requirements_whose_numbers_have_a_gap() {
    let page = with(PLATFORM_EXAMPLE, "2. The second.", "3. The second.");
    assert_eq!(
        requirement_problems(&page, 2),
        ["the requirements have the numbers [1, 3] instead of 1 to 2"]
    );
}

#[test]
fn rejects_other_support_than_the_display_backend_claims() {
    assert_eq!(
        support_problems(PLATFORM_EXAMPLE, &example_flags(), &[1, 3]),
        ["the requirements `1..=2` are stated, but the backend claims [1, 3]"]
    );
    let page = with(PLATFORM_EXAMPLE, "`clipboard: true`", "`clipboard: false`");
    assert_eq!(
        support_problems(&page, &example_flags(), &[1, 2]),
        [
            "the flags [(\"clipboard\", false), (\"overlay_role\", false)] are stated, but the backend has [(\"clipboard\", true), (\"overlay_role\", false)]"
        ]
    );
    let page = with(PLATFORM_EXAMPLE, "`clipboard: true`, ", "");
    assert_eq!(
        support_problems(&page, &example_flags(), &[1, 2]),
        [
            "the flags [(\"overlay_role\", false)] are stated, but the backend has [(\"clipboard\", true), (\"overlay_role\", false)]"
        ]
    );
    let page = with(PLATFORM_EXAMPLE, "passes requirements", "passes");
    assert_eq!(
        support_problems(&page, &example_flags(), &[1, 2]),
        [
            "`passes requirements `1..=<number>` under `DISPLAY_SUPPORT` (` is stated 0 times instead of once"
        ]
    );
    // An older statement elsewhere, and one without the flags.
    let page =
        format!("{PLATFORM_EXAMPLE}\nIt runs under\n`DISPLAY_SUPPORT` (`clipboard: false`).\n");
    assert_eq!(
        support_problems(&page, &example_flags(), &[1, 2]),
        ["`under `DISPLAY_SUPPORT` (` is stated 2 times instead of once"]
    );
    for list in ["not `clipboard: true`", "all `true`", "`clipboard: yes`"] {
        let page = with(PLATFORM_EXAMPLE, "`clipboard: true`", list);
        assert_eq!(
            support_problems(&page, &example_flags(), &[1, 2]),
            [format!(
                "`{list}, `overlay_role: false`` is no list of flags"
            )]
        );
    }
}

#[test]
fn finds_the_controls_of_a_crate_outside_its_tests() {
    let tree = Tree::from_files(&[
        (
            "c/src/lib.rs",
            "mod button;\nmod inner { impl<A: App> kosmo_ui::Control<A> for super::Label {} }\n#[cfg(test)]\nmod tests;\nimpl Label {}\nimpl Clone for Spare {}\n",
        ),
        (
            "c/src/button.rs",
            "mod parts;\nimpl<A: App> Control<A> for Button {}\n#[cfg(test)]\nimpl Control<Own> for Probe {}\n",
        ),
        (
            "c/src/button/parts/mod.rs",
            "impl<A: App> Control<A> for Part<A> {}\n",
        ),
        ("c/src/tests.rs", "impl Control<Own> for Fake {}\n"),
    ]);
    assert_eq!(
        controls(&tree, "c"),
        Ok(names(&["Button", "Label", "Part"]))
    );
    let tree = Tree::from_files(&[("c/src/lib.rs", "mod button;\n")]);
    assert_eq!(
        controls(&tree, "c"),
        Err("the module c/src/button has no file".to_string())
    );
}

#[test]
fn reads_constants_and_rejects_missing_or_computed_ones() {
    let file = syn::parse_file(
        "const COUNT: usize = 2;\nconst SUM: usize = 1 + 1;\nconst LIST: &[usize] = &[1, 2];\n\
         const SUPPORT: Support = Support { clipboard: true, overlay_role: false };\n\
         const REST: Support = Support { clipboard: true, ..Support::FULL };\n",
    )
    .unwrap();
    let value = |name| constant(&file, name).unwrap();
    assert_eq!(integer(value("COUNT")), Ok(2));
    assert_eq!(integers(value("LIST")), Ok(vec![1, 2]));
    assert_eq!(flags(value("SUPPORT")), Ok(example_flags()));
    assert!(integer(value("SUM")).is_err());
    assert!(integers(value("COUNT")).is_err());
    assert!(flags(value("REST")).is_err());
    assert_eq!(
        constant(&file, "ABSENT").err(),
        Some("there is no constant `ABSENT`".to_string())
    );
}

#[test]
fn rejects_a_crate_with_goldens_without_its_manifest() {
    let path = "framework/render/tests/golden/MANIFEST";
    let tree = Tree::from_files(&[(path, "digest  a\ndigest  b\n\n")]);
    assert_eq!(goldens(&tree, &SETS[0]), Ok(2));
    let tree = Tree::from_files(&[]);
    assert_eq!(
        goldens(&tree, &SETS[0]),
        Err(format!("{path} is not a tracked text file"))
    );
}
