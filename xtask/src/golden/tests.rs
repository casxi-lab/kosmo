use super::*;

const DIR: &str = "framework/render/tests/golden";
const MANIFEST: &str = "framework/render/tests/golden/MANIFEST";
const TESTS: &str = "framework/render/tests/golden.rs";
const NOT_A_DRAWN_GOLDEN: &str = "is not a golden: a golden directory holds MANIFEST and a regular file `<name>.px` or `<name>.tree` for each golden";
const COUNT_EXTENSIONS: [&str; 1] = [".count"];
const COUNT_REFERENCE: &str = "matches_count_golden";
const COUNT_DIR: &str = "desktop/calc/tests/golden";
const COUNT_MANIFEST: &str = "desktop/calc/tests/golden/MANIFEST";
const COUNT_TESTS: &str = "desktop/calc/tests/work_counts.rs";
const NOT_A_COUNT_GOLDEN: &str = "is not a golden: a golden directory holds MANIFEST and a regular file `<name>.count` for each golden";

/// A synthetic work-count golden set for testing per-set extensions,
/// reference function, test target, features and crate-level `cfg`.
const COUNTS: Goldens = Goldens {
    workspace: "desktop",
    package: "kosmo-calc",
    dir: "desktop/calc",
    test: "work_counts",
    features: &["call-probes"],
    extensions: &COUNT_EXTENSIONS,
    reference: COUNT_REFERENCE,
};

/// The bytes of the golden `name` in the fixtures.
fn bytes_of(name: &str) -> Vec<u8> {
    format!("pixels of {name}").into_bytes()
}

/// The manifest line of the golden `name` with the bytes of the fixtures.
fn line_of(name: &str) -> String {
    format!("{}  {name}\n", digest(&bytes_of(name)))
}

/// The two ignored tests that write the goldens.
const WRITERS: &str = "\n#[test]\n#[ignore = \"writes the goldens\"]\nfn write_goldens() -> Result<(), String> {\n    support::write()\n}\n\n#[test]\n#[ignore = \"draws the goldens again\"]\nfn redraw_goldens() -> Result<(), String> {\n    support::redraw()\n}\n";

/// A test file that defines `matches_golden` on lines 3 to 5, calls it
/// with each of `referenced`, the first on line 9 and each further one 5
/// lines later, and ends with the ignored tests that write the goldens.
fn tests_of(referenced: &[&str]) -> String {
    let mut tests = String::from(
        "pub mod support;\n\nfn matches_golden(name: &str) -> Result<(), String> {\n    support::check(name)\n}\n",
    );
    for name in referenced {
        tests.push_str(&format!(
            "\n#[test]\nfn draws() -> Result<(), String> {{\n    matches_golden(\"{name}\")\n}}\n"
        ));
    }
    tests.push_str(WRITERS);
    tests
}

/// A crate whose tests refer to `referenced` and whose golden directory
/// holds `files`, with the bytes of the fixtures, and `manifest`.
fn tree(files: &[&str], manifest: &str, referenced: &[&str]) -> Tree {
    let mut tree = Tree::from_files(&[(TESTS, &tests_of(referenced)), (MANIFEST, manifest)]);
    for name in files {
        let path = format!("{DIR}/{name}.px");
        tree.insert(&path, Entry::File(bytes_of(name)));
    }
    tree
}

/// Two goldens, each with its file, its line and a test.
fn valid() -> Tree {
    let manifest = line_of("fill-rect") + &line_of("glyphs");
    tree(
        &["fill-rect", "glyphs"],
        &manifest,
        &["fill-rect", "glyphs"],
    )
}

/// The crate with goldens of the fixtures, `kosmo-render`, the first of
/// [`SETS`].
const RENDER: [Goldens; 1] = [SETS[0]];

/// The problems of `tree`, with the goldens of [`RENDER`] alone, and how
/// many goldens its manifests list.
fn problems(tree: &Tree) -> (Vec<String>, usize) {
    let mut problems = Problems::default();
    let counted = check(tree, &RENDER, &mut problems);
    (problems.lines(), counted.listed)
}

#[test]
fn digests_are_sha_256_in_lowercase_hexadecimal() {
    assert_eq!(
        digest(b""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        digest(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}

#[test]
fn goldens_with_their_files_lines_and_tests_pass() {
    assert_eq!(problems(&valid()), (Vec::new(), 2));
}

#[test]
fn a_crate_without_goldens_passes() {
    let tree = Tree::from_files(&[(TESTS, &tests_of(&[]))]);
    assert_eq!(problems(&tree), (Vec::new(), 0));
}

/// The tree of [`valid`] with `old` replaced by `new`, once, in its test
/// file.
fn valid_with(old: &str, new: &str) -> Tree {
    let tests = tests_of(&["fill-rect", "glyphs"]);
    assert!(tests.contains(old), "{old}");
    let mut tree = valid();
    tree.insert(TESTS, Entry::File(tests.replacen(old, new, 1).into_bytes()));
    tree
}

#[test]
fn a_writer_that_is_not_ignored_is_reported() {
    let tree = valid_with("#[ignore = \"writes the goldens\"]\n", "");
    assert_eq!(
        problems(&tree).0,
        [format!(
            "{TESTS}: has no ignored test `write_goldens`, which `cargo xtask golden` runs"
        )]
    );
}

#[test]
fn a_renamed_writer_is_reported() {
    let tree = valid_with("fn redraw_goldens()", "fn redraw_all_goldens()");
    assert_eq!(
        problems(&tree).0,
        [
            format!(
                "{TESTS}: has no ignored test `redraw_goldens`, which `cargo xtask golden` runs"
            ),
            format!(
                "{TESTS}: ignores the test `redraw_all_goldens`; only the writers of the goldens are ignored"
            ),
        ]
    );
}

#[test]
fn an_ignored_comparison_is_reported() {
    let tree = valid_with("#[test]\nfn draws()", "#[test]\n#[ignore]\nfn draws()");
    assert_eq!(
        problems(&tree).0,
        [format!(
            "{TESTS}: ignores the test `draws`; only the writers of the goldens are ignored"
        )]
    );
}

#[test]
fn references_are_found_anywhere_in_the_crate_and_only_in_code() {
    let mut tree = valid();
    let support = "mod inner {\n    fn f() {\n        let _ = [support::golden::matches_golden(\"glyphs\")];\n    }\n}\n\
        /// matches_golden(\"orphan\")\nconst A: &str = \"matches_golden(\\\"orphan\\\")\";\n\
        // matches_golden(\"orphan\")\nfn g(name: &str) { matches_golden(name); matches_golden(&\"orphan\".to_string()); matches_golden[\"orphan\"]; }\n";
    tree.insert(
        "framework/render/tests/support/golden.rs",
        Entry::File(support.as_bytes().to_vec()),
    );
    // The reference outside the crate does not count.
    tree.insert(
        "framework/ui/tests/draw.rs",
        Entry::File(b"fn f() { matches_golden(\"orphan\"); }\n".to_vec()),
    );
    // Nor does a call in a file that is not Rust.
    tree.insert(
        "framework/render/README.md",
        Entry::File(b"matches_golden(\"orphan\")\n".to_vec()),
    );
    let manifest = line_of("fill-rect") + &line_of("glyphs") + &line_of("orphan");
    tree.insert(MANIFEST, Entry::File(manifest.into_bytes()));
    tree.insert(&format!("{DIR}/orphan.px"), Entry::File(bytes_of("orphan")));
    let (found, _) = problems(&tree);
    assert_eq!(
        found,
        [format!(
            "{MANIFEST}:3: golden orphan is not referenced by any test"
        )]
    );
}

#[test]
fn a_hand_edited_golden_is_reported() {
    let mut tree = valid();
    let mut bytes = bytes_of("fill-rect");
    bytes[0] ^= 1;
    let changed = digest(&bytes);
    tree.insert(&format!("{DIR}/fill-rect.px"), Entry::File(bytes));
    assert_eq!(
        problems(&tree).0,
        [format!(
            "{DIR}/fill-rect.px: SHA-256 {changed} differs from MANIFEST; goldens change only through cargo xtask golden"
        )]
    );
}

#[test]
fn a_golden_that_no_test_references_is_reported() {
    let manifest = line_of("fill-rect") + &line_of("orphan");
    let tree = tree(&["fill-rect", "orphan"], &manifest, &["fill-rect"]);
    assert_eq!(
        problems(&tree).0,
        [format!(
            "{MANIFEST}:2: golden orphan is not referenced by any test"
        )]
    );
}

#[test]
fn a_golden_without_a_file_is_reported() {
    let manifest = line_of("fill-rect") + &line_of("missing");
    let tree = tree(&["fill-rect"], &manifest, &["fill-rect", "missing"]);
    assert_eq!(
        problems(&tree).0,
        [format!("{MANIFEST}:2: golden missing has no file")]
    );
}

#[test]
fn a_file_that_the_manifest_lacks_is_reported() {
    let mut tree = valid();
    tree.insert(&format!("{DIR}/extra.px"), Entry::File(bytes_of("extra")));
    assert_eq!(
        problems(&tree).0,
        [format!("{DIR}/extra.px: golden extra is not in MANIFEST")]
    );
}

#[test]
fn each_bad_line_is_reported() {
    let digest = digest(b"other");
    let upper = digest.to_uppercase();
    let manifest = [
        line_of("fill-rect"),
        format!("{}  short\n", &digest[..63]),
        format!("{upper}  upper\n"),
        format!("{digest} one-space\n"),
        format!("{digest}  three  fields\n"),
        format!("{digest}  Fill_Rect\n"),
        format!("{digest}  crlf\r\n"),
        "\n".to_string(),
        format!("{}g  past-f\n", &digest[..63]),
        format!("{digest}  Fill-Rect\n"),
        format!("{digest}  fill_rect\n"),
        format!("{digest}  \n"),
        format!("{digest}0  long\n"),
        line_of("glyphs"),
    ]
    .concat();
    let tree = tree(
        &["fill-rect", "glyphs"],
        &manifest,
        &["fill-rect", "glyphs"],
    );
    let shape = "expected `<digest>  <name>`: the SHA-256 digest, two spaces and the name";
    let (found, count) = problems(&tree);
    assert_eq!(
        found,
        [
            format!(
                "{MANIFEST}:2: `{}` is not 64 lowercase hexadecimal digits",
                &digest[..63]
            ),
            format!("{MANIFEST}:3: `{upper}` is not 64 lowercase hexadecimal digits"),
            format!("{MANIFEST}:4: {shape}"),
            format!("{MANIFEST}:5: {shape}"),
            format!(
                "{MANIFEST}:6: `Fill_Rect` is not a golden name of lowercase letters, digits and `-`"
            ),
            format!(
                "{MANIFEST}:7: `crlf\r` is not a golden name of lowercase letters, digits and `-`"
            ),
            format!("{MANIFEST}:8: {shape}"),
            format!(
                "{MANIFEST}:9: `{}g` is not 64 lowercase hexadecimal digits",
                &digest[..63]
            ),
            format!(
                "{MANIFEST}:10: `Fill-Rect` is not a golden name of lowercase letters, digits and `-`"
            ),
            format!(
                "{MANIFEST}:11: `fill_rect` is not a golden name of lowercase letters, digits and `-`"
            ),
            format!("{MANIFEST}:12: `` is not a golden name of lowercase letters, digits and `-`"),
            format!("{MANIFEST}:13: `{digest}0` is not 64 lowercase hexadecimal digits"),
        ]
    );
    assert_eq!(count, 2);
}

#[test]
fn a_name_listed_twice_is_reported() {
    let manifest = line_of("fill-rect") + &line_of("glyphs") + &line_of("glyphs");
    let tree = tree(
        &["fill-rect", "glyphs"],
        &manifest,
        &["fill-rect", "glyphs"],
    );
    assert_eq!(
        problems(&tree).0,
        [format!(
            "{MANIFEST}:3: golden glyphs is listed twice, first on line 2"
        )]
    );
}

#[test]
fn unsorted_lines_are_reported() {
    let manifest = line_of("glyphs") + &line_of("fill-rect");
    let tree = tree(
        &["fill-rect", "glyphs"],
        &manifest,
        &["fill-rect", "glyphs"],
    );
    assert_eq!(
        problems(&tree).0,
        [format!(
            "{MANIFEST}:2: golden fill-rect follows glyphs; lines are sorted by name"
        )]
    );
}

#[test]
fn a_reference_to_a_golden_that_the_manifest_lacks_is_reported() {
    let manifest = line_of("fill-rect") + &line_of("glyphs");
    let tree = tree(
        &["fill-rect", "glyphs"],
        &manifest,
        &["fill-rect", "nowhere", "glyphs"],
    );
    assert_eq!(
        problems(&tree).0,
        [format!("{TESTS}:14: golden nowhere is not in MANIFEST")]
    );
}

#[test]
fn a_missing_manifest_lists_no_goldens() {
    let mut tree = Tree::from_files(&[(TESTS, &tests_of(&["fill-rect"]))]);
    tree.insert(
        &format!("{DIR}/fill-rect.px"),
        Entry::File(bytes_of("fill-rect")),
    );
    assert_eq!(
        problems(&tree),
        (
            vec![
                format!("{TESTS}:9: golden fill-rect is not in MANIFEST"),
                format!("{DIR}/fill-rect.px: golden fill-rect is not in MANIFEST"),
            ],
            0
        )
    );
}

#[test]
fn other_files_and_golden_directories_elsewhere_are_reported() {
    let mut tree = valid();
    for path in ["README.md", "Fill.px", "sub/fill-rect.px", "link.px"] {
        let entry = match path {
            "link.px" => Entry::Symlink("fill-rect.px".to_string()),
            _ => Entry::File(Vec::new()),
        };
        tree.insert(&format!("{DIR}/{path}"), entry);
    }
    tree.insert(
        "framework/platform/tests/golden/button.px",
        Entry::File(Vec::new()),
    );
    tree.insert("tests/golden/MANIFEST", Entry::File(Vec::new()));
    // Not in a golden directory.
    tree.insert(
        "framework/platform/tests/golden.rs",
        Entry::File(Vec::new()),
    );
    assert_eq!(
        problems(&tree).0,
        [
            "framework/platform/tests/golden/button.px: is in a golden directory that `cargo xtask golden` does not write".to_string(),
            format!("{DIR}/Fill.px: {NOT_A_DRAWN_GOLDEN}"),
            format!("{DIR}/README.md: {NOT_A_DRAWN_GOLDEN}"),
            format!("{DIR}/link.px: {NOT_A_DRAWN_GOLDEN}"),
            format!("{DIR}/sub/fill-rect.px: {NOT_A_DRAWN_GOLDEN}"),
            "tests/golden/MANIFEST: is in a golden directory that `cargo xtask golden` does not write".to_string(),
        ]
    );
}

#[test]
fn a_manifest_that_cannot_be_read_is_reported() {
    let mut tree = valid();
    tree.insert(MANIFEST, Entry::File(vec![0xff, b'\n']));
    let (found, count) = problems(&tree);
    assert!(
        found.contains(&format!("{MANIFEST}: is not UTF-8")),
        "{found:?}"
    );
    assert_eq!(count, 0);
    tree.insert(MANIFEST, Entry::Symlink("elsewhere".to_string()));
    let (found, count) = problems(&tree);
    let expected = format!("{MANIFEST}: is not a regular file");
    assert!(found.contains(&expected), "{found:?}");
    assert_eq!(count, 0);
}

#[test]
fn every_problem_is_reported_in_order() {
    let manifest = line_of("fill-rect") + &line_of("missing") + &line_of("orphan");
    let mut tree = tree(
        &["fill-rect", "orphan", "extra"],
        &manifest,
        &["fill-rect", "missing", "nowhere"],
    );
    tree.insert(&format!("{DIR}/fill-rect.px"), Entry::File(Vec::new()));
    let (found, count) = problems(&tree);
    assert_eq!(
        found,
        [
            format!("{TESTS}:19: golden nowhere is not in MANIFEST"),
            format!("{MANIFEST}:2: golden missing has no file"),
            format!("{MANIFEST}:3: golden orphan is not referenced by any test"),
            format!("{DIR}/extra.px: golden extra is not in MANIFEST"),
            format!(
                "{DIR}/fill-rect.px: SHA-256 {} differs from MANIFEST; goldens change only through cargo xtask golden",
                digest(b"")
            ),
        ]
    );
    assert_eq!(count, 3);
}

#[test]
fn the_goldens_of_this_repository_pass() {
    let tree = Tree::load(&repo::root()).expect("the repository is a Git working copy");
    let mut problems = Problems::default();
    let count = check(&tree, &SETS, &mut problems).listed;
    assert_eq!(problems.lines(), Vec::<String>::new());
    assert!(count > 0);
}

#[test]
fn the_git_attributes_keep_the_files_of_every_kind_of_golden_as_they_are() {
    // A checkout that converted the line ends of a golden's file would
    // give it another digest than MANIFEST lists, and so would a merge
    // of two changes of its text. Git takes the attributes of a path from
    // every `.gitattributes` on its way, a later line over an earlier one,
    // so Git itself is asked, for MANIFEST, a file of each kind in each
    // golden directory, whether such a file exists yet or not, and each
    // file there now.
    let tree = Tree::load(&repo::root()).expect("the repository is a Git working copy");
    let mut paths = Vec::new();
    for set in SETS {
        let dir = set.golden_dir();
        paths.push(format!("{dir}/MANIFEST"));
        paths.extend(
            set.extensions
                .iter()
                .map(|extension| format!("{dir}/name{extension}")),
        );
        // The files there now, too, since a rule can name some files alone.
        paths.extend(
            tree.entries()
                .map(|(path, _)| path)
                .filter(|path| repo::is_within(path, &dir) && !path.ends_with("/MANIFEST"))
                .map(str::to_string),
        );
    }
    // Work-count goldens use `.count` files under `tests/golden/`, which must
    // never be converted or merged as text either.
    paths.push(format!("{COUNT_DIR}/MANIFEST"));
    paths.push(format!("{COUNT_DIR}/name.count"));
    let mut git = std::process::Command::new("git");
    for variable in repo::REDIRECTS {
        git.env_remove(variable);
    }
    // GIT_ATTR_SOURCE would make Git read the attributes from a tree
    // instead of the work tree.
    git.env_remove("GIT_ATTR_SOURCE");
    let output = git
        .args(["check-attr", "text", "eol", "merge", "--"])
        .args(&paths)
        .current_dir(repo::root())
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    for path in &paths {
        let value = |attribute: &str| {
            let prefix = format!("{path}: {attribute}: ");
            text.lines()
                .find_map(|line| line.strip_prefix(prefix.as_str()))
                .unwrap_or_default()
                .to_string()
        };
        let expected = if path.ends_with("/MANIFEST") {
            [("text", "set"), ("eol", "lf")]
        } else {
            [("text", "unset"), ("merge", "unset")]
        };
        for (attribute, wanted) in expected {
            assert_eq!(value(attribute), wanted, "{path}: {attribute}");
        }
    }
}

#[test]
fn a_crate_with_goldens_without_its_test_file_is_reported() {
    // The fixtures hold the goldens of kosmo-render alone, so with every
    // crate of `SETS` the test files of all the others are missing.
    let mut problems = Problems::default();
    assert_eq!(check(&valid(), &SETS, &mut problems).listed, 2);
    let missing = |tests: &str| {
        [
            format!(
                "{tests}: has no ignored test `redraw_goldens`, which `cargo xtask golden` runs"
            ),
            format!(
                "{tests}: has no ignored test `write_goldens`, which `cargo xtask golden` runs"
            ),
        ]
    };
    assert_eq!(
        problems.lines(),
        [
            missing("desktop/calc/tests/work_counts.rs"),
            missing("display/compositor/tests/golden.rs"),
            missing("display/server/tests/golden.rs"),
            missing("framework/controls/tests/golden.rs"),
            missing("framework/math-controls/tests/golden.rs"),
            missing("framework/math-layout/tests/golden.rs"),
            missing("framework/text/tests/golden.rs"),
            missing("framework/ui/tests/golden.rs"),
        ]
        .concat()
    );
}

/// The first two of [`SETS`].
const TWO: [Goldens; 2] = [SETS[0], SETS[1]];

/// Two crates whose goldens have `sizes` in bytes, spread over the crates
/// and over pixel and layout tree goldens.
fn tree_of_sizes(sizes: &[usize]) -> Tree {
    let mut tree = Tree::from_files(&[]);
    for (at, set) in TWO.iter().enumerate() {
        let mut manifest = String::new();
        let mut names = Vec::new();
        for (golden, size) in sizes
            .iter()
            .enumerate()
            .filter(|(golden, _)| golden % 2 == at)
        {
            let name = format!("g{golden}");
            let bytes = vec![b'x'; *size];
            manifest.push_str(&format!("{}  {name}\n", digest(&bytes)));
            let extension = if golden % 3 == 0 { "tree" } else { "px" };
            let path = format!("{}/{name}.{extension}", set.golden_dir());
            tree.insert(&path, Entry::File(bytes));
            names.push(name);
        }
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        for (path, text) in [
            (format!("{}/MANIFEST", set.golden_dir()), manifest),
            (format!("{}/tests/golden.rs", set.dir), tests_of(&names)),
        ] {
            tree.insert(&path, Entry::File(text.into_bytes()));
        }
    }
    tree
}

/// The problems of the goldens of [`tree_of_sizes`], and what the step
/// counted.
fn problems_of_sizes(sizes: &[usize]) -> (Vec<String>, Counted) {
    let mut problems = Problems::default();
    let counted = check(&tree_of_sizes(sizes), &TWO, &mut problems);
    (problems.lines(), counted)
}

#[test]
fn a_golden_has_at_most_a_million_bytes() {
    let counted = |listed, bytes, largest| Counted {
        listed,
        bytes,
        largest,
    };
    assert_eq!(
        problems_of_sizes(&[1_000_000, 1_000_000, 5]),
        (Vec::new(), counted(3, 2_000_005, 1_000_000))
    );
    let message = |set: &Goldens, file: &str| {
        format!(
            "{}/{file}: has 1000001 bytes; the time budget of the check allows 1000000 for one golden",
            set.golden_dir()
        )
    };
    assert_eq!(
        problems_of_sizes(&[1_000_001, 1_000_001, 5]),
        (
            vec![message(&TWO[0], "g0.tree"), message(&TWO[1], "g1.px")],
            counted(3, 2_000_007, 1_000_001)
        )
    );
}

#[test]
fn all_goldens_together_have_at_most_their_share_of_bytes() {
    let mut sizes = [1_000_000; 9];
    sizes[8] = 590_271;
    let (found, counted) = problems_of_sizes(&sizes);
    assert_eq!(found, Vec::<String>::new());
    assert_eq!(counted.bytes, 8_590_271);
    sizes[8] += 1;
    let (found, counted) = problems_of_sizes(&sizes);
    assert_eq!(
        found,
        [
            "xtask/src/golden.rs: the goldens have 8590272 bytes together; the time budget of the check allows 8590271"
        ]
    );
    assert_eq!(counted.bytes, 8_590_272);
}

#[test]
fn the_step_fails_with_its_problems_and_counts_the_goldens() {
    let mut tree = valid();
    tree.insert(
        &format!("{DIR}/fill-rect.px"),
        Entry::File(b"edited".to_vec()),
    );
    let mut facts = Facts::new();
    let error = report(&tree, &RENDER, None, false, &mut facts).unwrap_err();
    assert!(
        error.starts_with(&format!("{DIR}/fill-rect.px: SHA-256 ")),
        "{error}"
    );
    // `edited` and `pixels of glyphs`.
    let counts = [
        ("goldens", "2"),
        ("golden_bytes", "22"),
        ("largest_golden_bytes", "16"),
        ("fonts", "0"),
    ];
    assert_eq!(
        facts,
        counts.map(|(key, value)| (key.to_string(), value.to_string()))
    );
    assert_eq!(
        report(&valid(), &RENDER, None, false, &mut Facts::new()),
        Ok(())
    );
}

#[test]
fn the_check_runs_the_goldens_step_on_this_repository() {
    let step = check::steps()
        .into_iter()
        .find(|step| step.name == "goldens")
        .unwrap();
    let check::Action::Internal(run) = step.action else {
        panic!("the goldens step is written in this crate");
    };
    let mut facts = Facts::new();
    assert_eq!(run(&repo::root(), &mut facts), Ok(()));
    let listed: usize = SETS
        .iter()
        .map(|set| {
            let manifest = format!("{}/MANIFEST", set.golden_dir());
            fs::read_to_string(repo::root().join(manifest))
                .unwrap()
                .lines()
                .count()
        })
        .sum();
    let sizes: Vec<u64> = SETS
        .iter()
        .flat_map(|set| {
            fs::read_dir(repo::root().join(set.golden_dir()))
                .unwrap()
                .map(move |entry| (set.extensions, entry.unwrap()))
        })
        .filter(|(extensions, entry)| {
            golden_name(&entry.file_name().to_string_lossy(), extensions).is_some()
        })
        .map(|(_, entry)| entry.metadata().unwrap().len())
        .collect();
    let bytes: u64 = sizes.iter().sum();
    let largest = sizes.iter().max().unwrap();
    let manifest = format!("{}/{}", crate::assets::FONTS.dir, crate::assets::MANIFEST);
    let fonts = fs::read_to_string(repo::root().join(manifest))
        .unwrap()
        .lines()
        .filter(|line| *line == "[[font]]")
        .count();
    let trusted = crate::trusted_assets::SPECS.len();
    assert_eq!(
        facts,
        [
            ("goldens".to_string(), listed.to_string()),
            ("golden_bytes".to_string(), bytes.to_string()),
            ("largest_golden_bytes".to_string(), largest.to_string()),
            ("fonts".to_string(), fonts.to_string()),
            ("trusted_assets".to_string(), trusted.to_string()),
        ]
    );
}

#[test]
fn the_command_runs_the_ignored_writers_of_each_crate() {
    let crates: Vec<(&str, &str, &str)> = SETS
        .iter()
        .map(|set| (set.workspace, set.package, set.dir))
        .collect();
    assert_eq!(
        crates,
        [
            ("framework", "kosmo-render", "framework/render"),
            ("framework", "kosmo-text", "framework/text"),
            ("framework", "kosmo-ui", "framework/ui"),
            ("framework", "kosmo-controls", "framework/controls"),
            (
                "framework",
                "kosmo-math-controls",
                "framework/math-controls"
            ),
            ("framework", "kosmo-math-layout", "framework/math-layout"),
            ("display", "kosmo-compositor", "display/compositor"),
            ("display", "kosmo-server", "display/server"),
            ("desktop", "kosmo-calc", "desktop/calc"),
        ]
    );
    let unique_dirs: BTreeSet<&str> = SETS.iter().map(|set| set.dir).collect();
    assert_eq!(unique_dirs.len(), SETS.len());
    for set in &SETS[..8] {
        assert_eq!(set.test, "golden");
        assert!(set.features.is_empty());
        assert_eq!(set.extensions, [".px", ".tree"]);
        assert_eq!(set.reference, "matches_golden");
        let args = |test: &str| set.writer(test).args.join(" ");
        let workspace = set.workspace;
        let package = set.package;
        let start = format!(
            "test --locked --manifest-path {workspace}/Cargo.toml -p {package} --test golden"
        );
        assert_eq!(
            args(WRITE),
            format!("{start} -- --ignored --exact write_goldens")
        );
        assert_eq!(
            args(REDRAW),
            format!("{start} -- --ignored --exact redraw_goldens")
        );
        assert_eq!(set.golden_dir(), format!("{}/tests/golden", set.dir));
        assert_eq!(
            set.redrawn(),
            format!("{workspace}/target/golden/{package}")
        );
    }
    let calc = SETS[8];
    assert_eq!(calc.test, "work_counts");
    assert_eq!(calc.features, ["call-probes"]);
    assert_eq!(calc.extensions, [".count"]);
    assert_eq!(calc.reference, "matches_count_golden");
    let start = "test --locked --manifest-path desktop/Cargo.toml -p kosmo-calc --features call-probes --test work_counts";
    assert_eq!(
        calc.writer(WRITE).args.join(" "),
        format!("{start} -- --ignored --exact write_goldens")
    );
    assert_eq!(
        calc.writer(REDRAW).args.join(" "),
        format!("{start} -- --ignored --exact redraw_goldens")
    );
    assert_eq!(calc.golden_dir(), "desktop/calc/tests/golden");
    assert_eq!(calc.redrawn(), "desktop/target/golden/kosmo-calc");
    assert_eq!(SETS[0].golden_dir(), DIR);
}

/// An empty scratch directory in this crate's ignored build directory.
fn scratch(name: &str) -> std::path::PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join(format!("golden-test-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn the_manifest_lists_every_golden_of_the_directory_by_name() {
    let dir = scratch("manifest");
    for name in ["glyphs", "clip-group", "fill-rect"] {
        fs::write(dir.join(format!("{name}.px")), bytes_of(name)).unwrap();
    }
    fs::write(dir.join("MANIFEST"), "stale\n").unwrap();
    // A file of the Finder, which the manifest leaves out.
    fs::write(dir.join(".DS_Store"), b"\0\0\0\x01Bud1").unwrap();
    let text = manifest_text(&digests_in(&dir, &EXTENSIONS).unwrap());
    let expected = line_of("clip-group") + &line_of("fill-rect") + &line_of("glyphs");
    assert_eq!(text, expected);
    let mut problems = Problems::default();
    let listed = parse_manifest("MANIFEST", &text, &mut problems);
    assert_eq!(problems.lines(), Vec::<String>::new());
    assert_eq!(listed.len(), 3);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_command_writes_every_golden_again_and_fails_without_any() {
    let root = scratch("update");
    let set = Goldens::drawn("w", "p", "c");
    let dir = root.join(set.golden_dir());
    fs::create_dir_all(&dir).unwrap();
    for name in ["fill-rect", "gone"] {
        fs::write(dir.join(format!("{name}.px")), bytes_of(name)).unwrap();
    }
    fs::write(dir.join(".DS_Store"), b"").unwrap();
    // A writer that writes nothing leaves no golden and no manifest.
    assert_eq!(
        write_set(&root, &set, || Ok(())),
        Err("golden: the test write_goldens of p wrote no golden into c/tests/golden".to_string())
    );
    assert!(!dir.join("fill-rect.px").exists() && !dir.join("gone.px").exists());
    assert!(!dir.join("MANIFEST").exists());
    // The file of a golden that the writer no longer writes goes.
    fs::write(dir.join("gone.px"), bytes_of("gone")).unwrap();
    let write = || {
        fs::write(dir.join("fill-rect.px"), bytes_of("fill-rect"))
            .map_err(|error| error.to_string())
    };
    assert_eq!(write_set(&root, &set, write), Ok(1));
    assert!(!dir.join("gone.px").exists() && dir.join(".DS_Store").exists());
    let manifest = fs::read_to_string(dir.join("MANIFEST")).unwrap();
    assert_eq!(manifest, line_of("fill-rect"));
    // The first writing creates the golden directory.
    let new = Goldens { dir: "d", ..set };
    let write = || {
        let dir = root.join(new.golden_dir());
        fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
        fs::write(dir.join("glyphs.px"), bytes_of("glyphs")).map_err(|error| error.to_string())
    };
    assert_eq!(write_set(&root, &new, write), Ok(1));
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_directory_with_another_file_gives_no_manifest() {
    for other in ["notes.txt", "Fill.px", "sub.px/", "Fill.tree", "sub.tree/"] {
        let dir = scratch("other");
        fs::write(dir.join("fill-rect.px"), bytes_of("fill-rect")).unwrap();
        match other.strip_suffix('/') {
            Some(sub) => fs::create_dir(dir.join(sub)).unwrap(),
            None => fs::write(dir.join(other), b"").unwrap(),
        }
        let error = digests_in(&dir, &EXTENSIONS).unwrap_err();
        let file = other.trim_end_matches('/');
        assert!(
            error.ends_with(&format!(
                "/{file} is not a golden `<name>.px` or `<name>.tree`"
            )),
            "{error}"
        );
        fs::remove_dir_all(&dir).unwrap();
    }
}

#[test]
fn verify_fails_when_any_golden_differs() {
    assert_eq!(verdict(6, 0), Ok(()));
    assert_eq!(
        verdict(6, 1),
        Err("golden: 1 of 6 goldens differ from MANIFEST".to_string())
    );
}

#[test]
fn a_test_that_runs_only_under_a_cfg_is_reported() {
    let message = |name: &str| {
        format!(
            "{TESTS}: compiles `{name}` only under a `cfg`; the tests of the goldens run on every target"
        )
    };
    let attribute = "#[cfg_attr(target_os = \"linux\", ignore)]";
    let tree = valid_with(
        "#[test]\nfn draws()",
        &format!("#[test]\n{attribute}\nfn draws()"),
    );
    assert_eq!(problems(&tree).0, [message("draws")]);
    let tree = valid_with("#[test]\nfn draws()", "#[cfg(any())]\n#[test]\nfn draws()");
    assert_eq!(problems(&tree).0, [message("draws")]);
    let tree = valid_with("pub mod support;\n", "#![cfg(any())]\n\npub mod support;\n");
    assert_eq!(problems(&tree).0, [message("crate")]);
    let inner = "#![cfg_attr(target_os = \"linux\", cfg(any()))]";
    let tree = valid_with(
        "pub mod support;\n",
        &format!("{inner}\n\npub mod support;\n"),
    );
    assert_eq!(problems(&tree).0, [message("crate")]);
    let tree = valid_with("pub mod support;\n", "#[cfg(any())]\npub mod support;\n");
    assert_eq!(problems(&tree).0, [message("support")]);
}

#[test]
fn a_comparison_outside_the_top_level_tests_is_reported() {
    let message = |line: usize| {
        format!("{TESTS}:{line}: golden fill-rect is compared outside the top-level tests")
    };
    let tree = valid_with(
        "#[test]\nfn draws()",
        "#[allow(dead_code, reason = \"r\")]\nfn draws()",
    );
    assert_eq!(problems(&tree).0, [message(9)]);
    let test = "#[test]\nfn draws() -> Result<(), String> {\n    matches_golden(\"fill-rect\")\n}";
    for attribute in ["#[ignore]", "#[cfg(any())]"] {
        let nested = format!(
            "mod later {{\n    #[test]\n    {attribute}\n    fn draws() -> Result<(), String> {{\n        super::matches_golden(\"fill-rect\")\n    }}\n}}"
        );
        assert_eq!(problems(&valid_with(test, &nested)).0, [message(11)]);
    }
    let unused = "#[allow(unused_macros, reason = \"r\")]\nmacro_rules! draws {\n    () => {\n        matches_golden(\"fill-rect\")\n    };\n}";
    assert_eq!(problems(&valid_with(test, unused)).0, [message(10)]);
}

#[test]
fn verify_compares_each_golden_drawn_or_listed_by_name() {
    let of = |name: &str| digest(&bytes_of(name));
    let drawn: BTreeMap<String, String> = [
        ("fill-rect", of("fill-rect")),
        ("glyphs", of("glyphs, drawn otherwise")),
        ("new", of("new")),
    ]
    .into_iter()
    .map(|(name, digest)| (name.to_string(), digest))
    .collect();
    let mut problems = Problems::default();
    let manifest = line_of("fill-rect") + &line_of("glyphs") + &line_of("gone");
    let listed = parse_manifest(MANIFEST, &manifest, &mut problems);
    assert_eq!(problems.lines(), Vec::<String>::new());
    let (lines, differ) = compare_digests(&drawn, &listed);
    assert_eq!(
        lines,
        [
            format!(
                "fill-rect: drawn {}, MANIFEST {}: same",
                of("fill-rect"),
                of("fill-rect")
            ),
            format!(
                "glyphs: drawn {}, MANIFEST {}: differs",
                of("glyphs, drawn otherwise"),
                of("glyphs")
            ),
            format!("gone: drawn -, MANIFEST {}: differs", of("gone")),
            format!("new: drawn {}, MANIFEST -: differs", of("new")),
        ]
    );
    assert_eq!(differ, 3);
    assert_eq!(compare_digests(&drawn, &BTreeMap::new()).1, 3);
    assert_eq!(
        compare_digests(&BTreeMap::new(), &BTreeMap::new()),
        (Vec::new(), 0)
    );
}

/// The bytes of the layout tree golden `name` in the fixtures.
fn tree_bytes_of(name: &str) -> Vec<u8> {
    format!("layout-tree 1\n0 parent - kind \"{name}\"\n").into_bytes()
}

/// The manifest line of the layout tree golden `name` with the bytes of
/// the fixtures.
fn tree_line_of(name: &str) -> String {
    format!("{}  {name}\n", digest(&tree_bytes_of(name)))
}

/// The tree of [`valid`] with the layout tree golden `layout-row` too: its
/// file, its line and a test.
fn valid_with_a_tree() -> Tree {
    let manifest = line_of("fill-rect") + &line_of("glyphs") + &tree_line_of("layout-row");
    let mut tree = tree(
        &["fill-rect", "glyphs"],
        &manifest,
        &["fill-rect", "glyphs", "layout-row"],
    );
    tree.insert(
        &format!("{DIR}/layout-row.tree"),
        Entry::File(tree_bytes_of("layout-row")),
    );
    tree
}

#[test]
fn layout_tree_goldens_with_their_files_lines_and_tests_pass() {
    assert_eq!(problems(&valid_with_a_tree()), (Vec::new(), 3));
}

#[test]
fn a_hand_edited_layout_tree_golden_is_reported() {
    let mut tree = valid_with_a_tree();
    let mut bytes = tree_bytes_of("layout-row");
    bytes.extend_from_slice(b"1 parent 0\n");
    let changed = digest(&bytes);
    tree.insert(&format!("{DIR}/layout-row.tree"), Entry::File(bytes));
    assert_eq!(
        problems(&tree).0,
        [format!(
            "{DIR}/layout-row.tree: SHA-256 {changed} differs from MANIFEST; goldens change only through cargo xtask golden"
        )]
    );
}

#[test]
fn a_layout_tree_file_that_the_manifest_lacks_is_reported() {
    let mut tree = valid_with_a_tree();
    tree.insert(
        &format!("{DIR}/layout-extra.tree"),
        Entry::File(tree_bytes_of("layout-extra")),
    );
    assert_eq!(
        problems(&tree).0,
        [format!(
            "{DIR}/layout-extra.tree: golden layout-extra is not in MANIFEST"
        )]
    );
}

#[test]
fn a_layout_tree_golden_that_no_test_references_is_reported() {
    let manifest = line_of("fill-rect") + &tree_line_of("layout-row");
    let mut tree = tree(&["fill-rect"], &manifest, &["fill-rect"]);
    tree.insert(
        &format!("{DIR}/layout-row.tree"),
        Entry::File(tree_bytes_of("layout-row")),
    );
    assert_eq!(
        problems(&tree).0,
        [format!(
            "{MANIFEST}:2: golden layout-row is not referenced by any test"
        )]
    );
}

#[test]
fn a_layout_tree_golden_without_a_file_is_reported() {
    let manifest = line_of("fill-rect") + &line_of("glyphs") + &tree_line_of("layout-row");
    let tree = tree(
        &["fill-rect", "glyphs"],
        &manifest,
        &["fill-rect", "glyphs", "layout-row"],
    );
    assert_eq!(
        problems(&tree).0,
        [format!("{MANIFEST}:3: golden layout-row has no file")]
    );
}

#[test]
fn a_golden_with_a_pixel_file_and_a_tree_file_is_reported() {
    let mut tree = valid_with_a_tree();
    tree.insert(
        &format!("{DIR}/layout-row.px"),
        Entry::File(bytes_of("layout-row")),
    );
    // The `.px` file comes first by path, so the `.tree` file is the second;
    // the manifest's digest is that of the first.
    let (found, count) = problems(&tree);
    assert_eq!(
        found,
        [
            format!(
                "{DIR}/layout-row.px: SHA-256 {} differs from MANIFEST; goldens change only through cargo xtask golden",
                digest(&bytes_of("layout-row"))
            ),
            format!(
                "{DIR}/layout-row.tree: golden layout-row has a second file; one name has one file"
            ),
        ]
    );
    assert_eq!(count, 3);
}

#[test]
fn other_files_beside_layout_tree_goldens_are_reported() {
    let mut tree = valid_with_a_tree();
    for path in [
        "Layout-Row.tree",
        "layout-row.tree.orig",
        "sub/layout-row.tree",
        "link.tree",
        ".tree",
    ] {
        let entry = match path {
            "link.tree" => Entry::Symlink("layout-row.tree".to_string()),
            _ => Entry::File(Vec::new()),
        };
        tree.insert(&format!("{DIR}/{path}"), entry);
    }
    tree.insert(
        "framework/platform/tests/golden/layout-row.tree",
        Entry::File(Vec::new()),
    );
    assert_eq!(
        problems(&tree).0,
        [
            "framework/platform/tests/golden/layout-row.tree: is in a golden directory that `cargo xtask golden` does not write".to_string(),
            format!("{DIR}/.tree: {NOT_A_DRAWN_GOLDEN}"),
            format!("{DIR}/Layout-Row.tree: {NOT_A_DRAWN_GOLDEN}"),
            format!("{DIR}/layout-row.tree.orig: {NOT_A_DRAWN_GOLDEN}"),
            format!("{DIR}/link.tree: {NOT_A_DRAWN_GOLDEN}"),
            format!("{DIR}/sub/layout-row.tree: {NOT_A_DRAWN_GOLDEN}"),
        ]
    );
}

#[test]
fn the_manifest_lists_layout_tree_goldens_beside_pixel_goldens() {
    // A file system can list the two files of one name in either order,
    // and for these two names APFS lists them in opposite orders.
    for name in ["glyphs", "clip-group"] {
        let dir = scratch(&format!("manifest-trees-{name}"));
        fs::write(dir.join(format!("{name}.px")), bytes_of(name)).unwrap();
        fs::write(dir.join("layout-row.tree"), tree_bytes_of("layout-row")).unwrap();
        let text = manifest_text(&digests_in(&dir, &EXTENSIONS).unwrap());
        assert_eq!(text, line_of(name) + &tree_line_of("layout-row"));
        // A second file of one name gives no manifest, and the error names
        // the second by name, whatever the order of the directory.
        fs::write(dir.join(format!("{name}.tree")), tree_bytes_of(name)).unwrap();
        let error = digests_in(&dir, &EXTENSIONS).unwrap_err();
        let second =
            format!("/{name}.tree is a second file of the golden {name}, beside {name}.px");
        assert!(error.ends_with(&second), "{error}");
        fs::remove_dir_all(&dir).unwrap();
    }
}

#[test]
fn the_command_writes_layout_tree_goldens_again() {
    let root = scratch("update-trees");
    let set = Goldens::drawn("w", "p", "c");
    let dir = root.join(set.golden_dir());
    fs::create_dir_all(&dir).unwrap();
    for name in ["layout-row", "layout-gone"] {
        fs::write(dir.join(format!("{name}.tree")), tree_bytes_of(name)).unwrap();
    }
    fs::write(dir.join("glyphs.px"), bytes_of("glyphs")).unwrap();
    // The files of every golden go before the writer runs, so the file of
    // a layout tree that the writer no longer writes goes too.
    let write = || {
        assert!(!dir.join("layout-row.tree").exists() && !dir.join("glyphs.px").exists());
        fs::write(dir.join("layout-row.tree"), tree_bytes_of("layout-row"))
            .map_err(|error| error.to_string())
    };
    assert_eq!(write_set(&root, &set, write), Ok(1));
    assert!(!dir.join("layout-gone.tree").exists());
    let manifest = fs::read_to_string(dir.join("MANIFEST")).unwrap();
    assert_eq!(manifest, tree_line_of("layout-row"));
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn verify_passes_when_redrawn_goldens_match_manifest() {
    let root = scratch("verify-pass");
    let set = Goldens::drawn("w", "p", "c");
    let golden_dir = root.join(set.golden_dir());
    fs::create_dir_all(&golden_dir).unwrap();
    let manifest_text = line_of("fill-rect") + &tree_line_of("layout-row");
    fs::write(golden_dir.join("MANIFEST"), &manifest_text).unwrap();

    // Pre-populate a stale file in the redrawn directory to confirm verify_with
    // cleans it before invoking the writer.
    let out = root.join(set.redrawn());
    fs::create_dir_all(&out).unwrap();
    fs::write(out.join("stale.px"), b"stale").unwrap();

    let mut seen_args = Vec::new();
    let code = verify_with(&root, &[set], |run_root, cmd| {
        assert_eq!(run_root, root);
        assert!(
            !out.exists(),
            "redrawn directory should be removed before redrawing"
        );
        seen_args = cmd.args.clone();
        fs::create_dir_all(&out).map_err(|error| error.to_string())?;
        fs::write(out.join("fill-rect.px"), bytes_of("fill-rect"))
            .map_err(|error| error.to_string())?;
        fs::write(out.join("layout-row.tree"), tree_bytes_of("layout-row"))
            .map_err(|error| error.to_string())?;
        Ok(())
    });
    assert_eq!(code, ExitCode::SUCCESS);
    assert_eq!(seen_args.last().map(String::as_str), Some(REDRAW));
    assert_eq!(
        fs::read_to_string(golden_dir.join("MANIFEST")).unwrap(),
        manifest_text
    );
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn verify_fails_when_redrawn_goldens_differ_from_manifest() {
    let root = scratch("verify-fail");
    let set = Goldens::drawn("w", "p", "c");
    let golden_dir = root.join(set.golden_dir());
    fs::create_dir_all(&golden_dir).unwrap();
    let manifest_text = line_of("fill-rect") + &tree_line_of("layout-row");
    fs::write(golden_dir.join("MANIFEST"), &manifest_text).unwrap();

    let out = root.join(set.redrawn());
    fs::create_dir_all(&out).unwrap();
    fs::write(out.join("stale.px"), b"stale").unwrap();

    let mut calls = 0;
    let code = verify_with(&root, &[set], |run_root, cmd| {
        calls += 1;
        assert_eq!(run_root, root);
        assert!(!out.exists());
        assert_eq!(cmd.args.last().map(String::as_str), Some(REDRAW));
        fs::create_dir_all(&out).map_err(|error| error.to_string())?;
        fs::write(out.join("fill-rect.px"), b"drifted pixels")
            .map_err(|error| error.to_string())?;
        fs::write(out.join("layout-row.tree"), tree_bytes_of("layout-row"))
            .map_err(|error| error.to_string())?;
        Ok(())
    });
    assert_eq!(code, ExitCode::FAILURE);
    assert_eq!(calls, 1);
    assert_eq!(
        fs::read_to_string(golden_dir.join("MANIFEST")).unwrap(),
        manifest_text
    );
    fs::remove_dir_all(&root).unwrap();
}

/// The bytes of the work-count golden `name` in the synthetic count fixtures.
fn count_bytes_of(name: &str) -> Vec<u8> {
    format!("work-counts 1\nscene {name}\nrects 1\n").into_bytes()
}

/// The manifest line of the work-count golden `name`.
fn count_line_of(name: &str) -> String {
    format!("{}  {name}\n", digest(&count_bytes_of(name)))
}

/// A synthetic `desktop/calc/tests/work_counts.rs` file with `header` at
/// top (for crate-level `#![cfg(...)]` tests) calling `reference` for each
/// named count golden.
fn count_tests_of(header: &str, reference: &str, referenced: &[&str]) -> String {
    let mut tests = format!(
        "{header}fn {reference}(name: &str) -> Result<(), String> {{\n    let _ = name;\n    Ok(())\n}}\n"
    );
    for name in referenced {
        tests.push_str(&format!(
            "\n#[test]\nfn checks() -> Result<(), String> {{\n    {reference}(\"{name}\")\n}}\n"
        ));
    }
    tests.push_str(WRITERS);
    tests
}

/// The synthetic work-count golden names used across the count-set tests.
const COUNT_NAMES: [&str; 2] = ["input-key-480x200", "palette-blink-2400x1080"];

/// A valid synthetic work-count golden tree gated on `call-probes`.
fn valid_counts() -> Tree {
    valid_counts_with("#![cfg(feature = \"call-probes\")]\n\n")
}

/// A synthetic work-count golden tree whose test file starts with `header`.
fn valid_counts_with(header: &str) -> Tree {
    let manifest = count_line_of(COUNT_NAMES[0]) + &count_line_of(COUNT_NAMES[1]);
    let tests = count_tests_of(header, COUNT_REFERENCE, &COUNT_NAMES);
    let mut tree = Tree::from_files(&[(COUNT_TESTS, &tests), (COUNT_MANIFEST, &manifest)]);
    for name in COUNT_NAMES {
        tree.insert(
            &format!("{COUNT_DIR}/{name}.count"),
            Entry::File(count_bytes_of(name)),
        );
    }
    tree
}

fn count_problems(tree: &Tree) -> (Vec<String>, usize) {
    let mut problems = Problems::default();
    let counted = check(tree, &[COUNTS], &mut problems);
    (problems.lines(), counted.listed)
}

#[test]
fn work_count_goldens_pass_and_writer_passes_features_and_test_name() {
    assert_eq!(count_problems(&valid_counts()), (Vec::new(), 2));
    // Single-feature sets also accept `all(feature = "...")`.
    let single_all = valid_counts_with("#![cfg(all(feature = \"call-probes\"))]\n\n");
    assert_eq!(count_problems(&single_all), (Vec::new(), 2));

    // Multi-feature sets accept an order-independent exact `all(...)` gate.
    let multi = Goldens {
        features: &["call-probes", "test-hooks"],
        ..COUNTS
    };
    let multi_tree =
        valid_counts_with("#![cfg(all(feature = \"test-hooks\", feature = \"call-probes\"))]\n\n");
    let mut found = Problems::default();
    assert_eq!(check(&multi_tree, &[multi], &mut found).listed, 2);
    assert_eq!(found.lines(), Vec::<String>::new());

    // Writer and redrawer carry `--features` and the per-set `--test`.
    let start = "test --locked --manifest-path desktop/Cargo.toml -p kosmo-calc --features call-probes --test work_counts";
    assert_eq!(
        COUNTS.writer(WRITE).args.join(" "),
        format!("{start} -- --ignored --exact write_goldens")
    );
    assert_eq!(
        COUNTS.writer(REDRAW).args.join(" "),
        format!("{start} -- --ignored --exact redraw_goldens")
    );
    assert_eq!(
        multi.writer(WRITE).args.join(" "),
        "test --locked --manifest-path desktop/Cargo.toml -p kosmo-calc --features call-probes,test-hooks --test work_counts -- --ignored --exact write_goldens"
    );
}

#[test]
fn count_set_writes_cleans_stale_files_and_verifies() {
    let root = scratch("counts-update-verify");
    let set = Goldens {
        workspace: "w",
        package: "p",
        dir: "c",
        ..COUNTS
    };
    let golden_dir = root.join(set.golden_dir());
    let write = || {
        fs::create_dir_all(&golden_dir).map_err(|error| error.to_string())?;
        fs::write(
            golden_dir.join("input-key-480x200.count"),
            count_bytes_of("input-key-480x200"),
        )
        .map_err(|error| error.to_string())
    };
    assert_eq!(write_set(&root, &set, write), Ok(1));
    assert_eq!(
        fs::read_to_string(golden_dir.join("MANIFEST")).unwrap(),
        count_line_of("input-key-480x200")
    );

    // Pre-existing stale `.count` files are removed before rewriting, while a
    // stray `.px` file fails cleanup before deleting anything.
    fs::write(golden_dir.join("gone.count"), count_bytes_of("gone")).unwrap();
    fs::write(golden_dir.join("stray.px"), bytes_of("stray")).unwrap();
    let error = write_set(&root, &set, write).unwrap_err();
    assert!(
        error.ends_with("/stray.px is not a golden `<name>.count`"),
        "{error}"
    );
    assert!(golden_dir.join("gone.count").exists());
    fs::remove_file(golden_dir.join("stray.px")).unwrap();
    assert_eq!(write_set(&root, &set, write), Ok(1));
    assert!(!golden_dir.join("gone.count").exists());

    // `verify_with` checks redrawn `.count` files and passes the feature-gated
    // redraw command.
    let out = root.join(set.redrawn());
    let mut seen_args = Vec::new();
    let code = verify_with(&root, &[set], |_, cmd| {
        seen_args = cmd.args.clone();
        fs::create_dir_all(&out).map_err(|error| error.to_string())?;
        fs::write(
            out.join("input-key-480x200.count"),
            count_bytes_of("input-key-480x200"),
        )
        .map_err(|error| error.to_string())
    });
    assert_eq!(code, ExitCode::SUCCESS);
    assert_eq!(
        seen_args.join(" "),
        "test --locked --manifest-path w/Cargo.toml -p p --features call-probes --test work_counts -- --ignored --exact redraw_goldens"
    );
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_count_set_missing_its_own_test_file_is_reported() {
    // Putting the writers in `tests/golden.rs` instead of `tests/work_counts.rs`
    // does not satisfy a set whose `test` is `work_counts`.
    let manifest = count_line_of("input-key-480x200");
    let wrong_file = count_tests_of(
        "#![cfg(feature = \"call-probes\")]\n\n",
        COUNT_REFERENCE,
        &["input-key-480x200"],
    );
    let mut tree = Tree::from_files(&[
        ("desktop/calc/tests/golden.rs", &wrong_file),
        (COUNT_MANIFEST, &manifest),
    ]);
    tree.insert(
        &format!("{COUNT_DIR}/input-key-480x200.count"),
        Entry::File(count_bytes_of("input-key-480x200")),
    );
    assert_eq!(
        count_problems(&tree).0,
        [
            format!(
                "{COUNT_TESTS}: has no ignored test `redraw_goldens`, which `cargo xtask golden` runs"
            ),
            format!(
                "{COUNT_TESTS}: has no ignored test `write_goldens`, which `cargo xtask golden` runs"
            ),
        ]
    );
}

#[test]
fn count_and_drawn_extensions_are_isolated_per_set() {
    // A count set rejects `.px`, `.tree`, and nameless `.count`.
    let mut counts = valid_counts();
    for bad in ["extra.px", "extra.tree", ".count"] {
        counts.insert(&format!("{COUNT_DIR}/{bad}"), Entry::File(Vec::new()));
    }
    assert_eq!(
        count_problems(&counts).0,
        [
            format!("{COUNT_DIR}/.count: {NOT_A_COUNT_GOLDEN}"),
            format!("{COUNT_DIR}/extra.px: {NOT_A_COUNT_GOLDEN}"),
            format!("{COUNT_DIR}/extra.tree: {NOT_A_COUNT_GOLDEN}"),
        ]
    );

    // Existing drawn sets still reject `.count`.
    let mut drawn = valid();
    drawn.insert(
        &format!("{DIR}/extra.count"),
        Entry::File(count_bytes_of("extra")),
    );
    assert_eq!(
        problems(&drawn).0,
        [format!("{DIR}/extra.count: {NOT_A_DRAWN_GOLDEN}")]
    );

    // `digests_in` enforces each set's extension list on disk too.
    let dir = scratch("ext-isolation");
    fs::write(dir.join("scene.px"), bytes_of("scene")).unwrap();
    let error = digests_in(&dir, &COUNT_EXTENSIONS).unwrap_err();
    assert!(
        error.ends_with("/scene.px is not a golden `<name>.count`"),
        "{error}"
    );
    fs::remove_file(dir.join("scene.px")).unwrap();
    fs::write(dir.join("scene.count"), count_bytes_of("scene")).unwrap();
    let error = digests_in(&dir, &EXTENSIONS).unwrap_err();
    assert!(
        error.ends_with("/scene.count is not a golden `<name>.px` or `<name>.tree`"),
        "{error}"
    );
    fs::remove_dir_all(&dir).unwrap();
}

fn count_cfg_message(name: &str) -> String {
    format!(
        "{COUNT_TESTS}: compiles `{name}` only under a `cfg`; only a crate-level `#![cfg(...)]` for the set's features is allowed"
    )
}

fn valid_counts_replacing(old: &str, new: &str) -> Tree {
    let mut tree = valid_counts();
    let base = count_tests_of(
        "#![cfg(feature = \"call-probes\")]\n\n",
        COUNT_REFERENCE,
        &COUNT_NAMES,
    );
    assert!(
        base.contains(old),
        "expected {old:?} in synthetic count tests"
    );
    tree.insert(
        COUNT_TESTS,
        Entry::File(base.replacen(old, new, 1).into_bytes()),
    );
    tree
}

#[test]
fn only_the_exact_crate_level_feature_cfg_is_allowed_on_a_count_set() {
    let bad_headers = [
        "#![cfg(feature = \"other\")]\n\n",
        "#![cfg(all(feature = \"other\"))]\n\n",
        "#![cfg(target_feature = \"call-probes\")]\n\n",
        "#![cfg(all())]\n\n",
        "#![cfg(all(false, feature = \"call-probes\"))]\n\n",
        "#![cfg(all(all(feature = \"call-probes\")))]\n\n",
        "#![cfg(any(feature = \"call-probes\", unix))]\n\n",
        "#![cfg(all(feature = \"call-probes\", unix))]\n\n",
        "#![cfg(not(feature = \"call-probes\"))]\n\n",
        "#![cfg(all(feature = \"call-probes\", feature = \"call-probes\"))]\n\n",
        "#![cfg(feature = #[allow(dead_code)] \"call-probes\")]\n\n",
        "#![cfg(feature = \"call-probes\"suf)]\n\n",
        "#![cfg(feature = \"call-probes\")]\n#![cfg(feature = \"call-probes\")]\n\n",
        "#![cfg(feature = \"call-probes\")]\n#![cfg(unix)]\n\n",
        "#![cfg_attr(unix, cfg(feature = \"call-probes\"))]\n\n",
        "#![r#cfg(any())]\n\n",
        "#![cfg(feature = \"call-probes\")]\n#![r#cfg(any())]\n\n",
        "#![r#cfg_attr(all(), cfg(any()))]\n\n",
    ];
    for header in bad_headers {
        let tree = valid_counts_with(header);
        assert_eq!(
            count_problems(&tree).0,
            [count_cfg_message("crate")],
            "{header}"
        );
    }

    // Multi-feature sets also reject missing, wrong-name, extra, duplicated,
    // nested or `any(...)` predicates.
    let multi = Goldens {
        features: &["call-probes", "test-hooks"],
        ..COUNTS
    };
    let bad_multi_headers = [
        "#![cfg(feature = \"call-probes\")]\n\n",
        "#![cfg(all(feature = \"call-probes\", feature = \"other\"))]\n\n",
        "#![cfg(any(feature = \"call-probes\", feature = \"test-hooks\"))]\n\n",
        "#![cfg(all(feature = \"call-probes\", feature = \"test-hooks\", feature = \"extra\"))]\n\n",
        "#![cfg(all(feature = \"call-probes\", feature = \"test-hooks\", feature = \"call-probes\"))]\n\n",
        "#![cfg(all(all(feature = \"call-probes\"), feature = \"test-hooks\"))]\n\n",
    ];
    for header in bad_multi_headers {
        let tree = valid_counts_with(header);
        let mut found = Problems::default();
        check(&tree, &[multi], &mut found);
        assert_eq!(found.lines(), [count_cfg_message("crate")], "{header}");
    }

    // A misconfigured set listing duplicate features rejects crate-level `cfg`,
    // including `all(feature = "call-probes")` which exercises the deduplication guard.
    let dup = Goldens {
        features: &["call-probes", "call-probes"],
        ..COUNTS
    };
    for header in [
        "#![cfg(feature = \"call-probes\")]\n\n",
        "#![cfg(all(feature = \"call-probes\"))]\n\n",
        "#![cfg(all(feature = \"call-probes\", feature = \"call-probes\"))]\n\n",
    ] {
        let tree = valid_counts_with(header);
        let mut found = Problems::default();
        check(&tree, &[dup], &mut found);
        assert_eq!(found.lines(), [count_cfg_message("crate")], "{header}");
    }

    // Omitting `#![cfg(...)]` altogether on a feature-gated set is also allowed
    // (it runs unconditionally rather than skipping tests).
    assert_eq!(count_problems(&valid_counts_with("")), (Vec::new(), 2));
}

#[test]
fn function_and_module_cfg_attributes_are_forbidden_on_a_count_set() {
    for attr in [
        "#[cfg(feature = \"call-probes\")]",
        "#[cfg_attr(unix, ignore)]",
        "#[r#cfg(feature = \"call-probes\")]",
    ] {
        let fn_cfg = valid_counts_replacing(
            "#[test]\nfn checks()",
            &format!("{attr}\n#[test]\nfn checks()"),
        );
        assert_eq!(
            count_problems(&fn_cfg).0,
            [count_cfg_message("checks")],
            "{attr}"
        );

        let mut mod_cfg = valid_counts();
        let tests = format!(
            "{}\n{attr}\nmod helpers {{}}\n",
            count_tests_of(
                "#![cfg(feature = \"call-probes\")]\n\n",
                COUNT_REFERENCE,
                &COUNT_NAMES,
            )
        );
        mod_cfg.insert(COUNT_TESTS, Entry::File(tests.into_bytes()));
        assert_eq!(
            count_problems(&mod_cfg).0,
            [count_cfg_message("helpers")],
            "{attr}"
        );
    }

    let mut inner_mod_cfg = valid_counts();
    let tests = format!(
        "{}\nmod inner {{\n    #![cfg(feature = \"call-probes\")]\n}}\n",
        count_tests_of(
            "#![cfg(feature = \"call-probes\")]\n\n",
            COUNT_REFERENCE,
            &COUNT_NAMES,
        )
    );
    inner_mod_cfg.insert(COUNT_TESTS, Entry::File(tests.into_bytes()));
    assert_eq!(
        count_problems(&inner_mod_cfg).0,
        [count_cfg_message("inner")]
    );

    let inner_fn_cfg = valid_counts_replacing(
        "fn checks() -> Result<(), String> {\n",
        "fn checks() -> Result<(), String> {\n    #![cfg(feature = \"call-probes\")]\n",
    );
    assert_eq!(
        count_problems(&inner_fn_cfg).0,
        [count_cfg_message("checks")]
    );
}

#[test]
fn raw_ignore_attribute_cannot_bypass_ignored_test_check() {
    let raw_ignore =
        valid_counts_replacing("#[test]\nfn checks()", "#[test]\n#[r#ignore]\nfn checks()");
    assert_eq!(
        count_problems(&raw_ignore).0,
        [format!(
            "{COUNT_TESTS}: ignores the test `checks`; only the writers of the goldens are ignored"
        )]
    );
}

#[test]
fn drawn_sets_still_forbid_all_crate_level_cfg_attributes() {
    for header in [
        "#![cfg(feature = \"call-probes\")]",
        "#![cfg(all())]",
        "#![r#cfg(any())]",
    ] {
        let drawn_cfg = valid_with(
            "pub mod support;\n",
            &format!("{header}\n\npub mod support;\n"),
        );
        assert_eq!(
            problems(&drawn_cfg).0,
            [format!(
                "{TESTS}: compiles `crate` only under a `cfg`; the tests of the goldens run on every target"
            )],
            "{header}"
        );
    }
}

#[test]
fn reference_functions_are_isolated_per_set() {
    // A count set ignores calls to `matches_golden`.
    let mut counts = valid_counts();
    let wrong_ref = count_tests_of(
        "#![cfg(feature = \"call-probes\")]\n\n",
        REFERENCE,
        &COUNT_NAMES,
    );
    counts.insert(COUNT_TESTS, Entry::File(wrong_ref.into_bytes()));
    assert_eq!(
        count_problems(&counts).0,
        [
            format!("{COUNT_MANIFEST}:1: golden input-key-480x200 is not referenced by any test"),
            format!(
                "{COUNT_MANIFEST}:2: golden palette-blink-2400x1080 is not referenced by any test"
            ),
        ]
    );

    // Calling the count reference function outside a top-level `#[test]`, or
    // inside either ignored writer (`write_goldens` or `redraw_goldens`), is reported.
    let outside = valid_counts_replacing(
        "#[test]\nfn checks()",
        "#[allow(dead_code, reason = \"r\")]\nfn checks()",
    );
    assert_eq!(
        count_problems(&outside).0,
        [format!(
            "{COUNT_TESTS}:10: golden input-key-480x200 is compared outside the top-level tests"
        )]
    );

    for (body, line) in [("support::write()", 16), ("support::redraw()", 22)] {
        let mut in_writer = valid_counts();
        let writer_ref = count_tests_of(
            "#![cfg(feature = \"call-probes\")]\n\n",
            COUNT_REFERENCE,
            &[COUNT_NAMES[1]],
        )
        .replace(body, "matches_count_golden(\"input-key-480x200\")");
        in_writer.insert(COUNT_TESTS, Entry::File(writer_ref.into_bytes()));
        assert_eq!(
            count_problems(&in_writer).0,
            [format!(
                "{COUNT_TESTS}:{line}: golden input-key-480x200 is compared outside the top-level tests"
            )],
            "{body}"
        );
    }

    // Existing drawn sets ignore calls to `matches_count_golden`.
    let drawn = valid_with(
        "matches_golden(\"fill-rect\")",
        "matches_count_golden(\"fill-rect\")",
    );
    assert_eq!(
        problems(&drawn).0,
        [format!(
            "{MANIFEST}:1: golden fill-rect is not referenced by any test"
        )]
    );
}
