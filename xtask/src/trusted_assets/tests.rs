use std::collections::BTreeSet;
use std::path::PathBuf;

use super::*;
use crate::check::Facts;
use crate::repo;

const MANIFEST_PATH: &str = "display/server/assets/trusted/MANIFEST.toml";
const LICENSE_PATH: &str = "display/server/assets/trusted/LICENSE";

fn fake_px(spec: AssetSpec, fill: u8) -> Vec<u8> {
    let pixels = vec![fill; (spec.width as usize) * (spec.height as usize) * 4];
    encode_px(spec.width, spec.height, &pixels)
}

fn valid_tree() -> Tree {
    let license = b"MIT License\n\nCopyright (c) 2026 Test\n".to_vec();
    let mut tree = Tree::from_files(&[]);
    tree.insert(LICENSE_FILE, Entry::File(license.clone()));
    tree.insert(LICENSE_PATH, Entry::File(license.clone()));

    let mut manifest = format!(
        "license = \"{LICENSE}\"\n\
         license-file = \"{LICENSE_FILE}\"\n\
         license-bytes = {}\n\
         license-sha256 = \"{}\"\n",
        license.len(),
        golden::digest(&license)
    );

    let custom = render_custom_assets();
    for (idx, spec) in SPECS.iter().enumerate() {
        let bytes = custom
            .get(spec.file)
            .cloned()
            .unwrap_or_else(|| fake_px(*spec, (idx as u8).wrapping_add(1)));
        let sha = golden::digest(&bytes);
        manifest.push_str(&format!(
            "\n[[asset]]\n\
             file = \"{}\"\n\
             width = {}\n\
             height = {}\n\
             format = \"{FORMAT}\"\n\
             generator = \"{}\"\n\
             license = \"{LICENSE}\"\n\
             bytes = {}\n\
             sha256 = \"{sha}\"\n",
            spec.file,
            spec.width,
            spec.height,
            spec.generator,
            bytes.len()
        ));
        tree.insert(&format!("{DIR}/{}", spec.file), Entry::File(bytes));
    }

    tree.insert(MANIFEST_PATH, Entry::File(manifest.into_bytes()));
    tree
}

fn problems(tree: &Tree) -> (Vec<String>, usize) {
    let mut problems = Problems::default();
    let count = check(tree, &mut problems);
    (problems.lines(), count)
}

fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join(format!("trusted-assets-test-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn specs_are_sorted_unique_and_partitioned_18_custom_plus_9_text() {
    assert_eq!(SPECS.len(), 27);
    let mut prev: Option<&str> = None;
    let mut custom = 0;
    let mut text = 0;
    for spec in SPECS {
        if let Some(before) = prev {
            assert!(
                before < spec.file,
                "{} must sort after {}",
                spec.file,
                before
            );
        }
        prev = Some(spec.file);
        match spec.generator {
            GENERATOR_CUSTOM => custom += 1,
            GENERATOR_TEXT => text += 1,
            other => panic!("unexpected generator {other}"),
        }
    }
    assert_eq!((custom, text), (18, 9));

    let rendered = render_custom_assets();
    assert_eq!(rendered.len(), 18);
    let unique: BTreeSet<&Vec<u8>> = rendered.values().collect();
    assert_eq!(unique.len(), 18, "all 18 custom bitmaps must be distinct");
    for (file, bytes) in &rendered {
        let spec = spec_for(file).expect("custom asset in SPECS");
        assert_eq!(bytes.len() as u64, spec.expected_bytes(), "{file}");
        assert_eq!(
            px_header(bytes),
            Some([
                spec.width,
                spec.height,
                spec.width * 4,
                FORMAT_CODE_RGBA8_PREMUL
            ]),
            "{file}"
        );
        assert!(
            bytes[PX_HEADER_BYTES..]
                .as_chunks::<4>()
                .0
                .iter()
                .all(|px| px[3] == 255),
            "{file} must be opaque"
        );
    }
}

#[test]
fn valid_trusted_assets_pass_and_tampering_is_reported() {
    let base = valid_tree();
    assert_eq!(problems(&base), (Vec::new(), 27));

    // Flip one pixel byte in a text-rendered label asset (caught by MANIFEST SHA-256).
    let mut tampered = base.clone();
    let target = format!("{DIR}/status-unknown.px");
    let Entry::File(mut bytes) = tampered.entry(&target).unwrap().clone() else {
        panic!("expected file");
    };
    bytes[PX_HEADER_BYTES] ^= 0xFF;
    tampered.insert(&target, Entry::File(bytes));
    let (found, count) = problems(&tampered);
    assert_eq!(count, 27);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0].starts_with(&format!("{target}: SHA-256 ")),
        "{found:?}"
    );

    // Forge both a custom bitmap and its MANIFEST SHA-256 together: in-memory generator check catches it.
    let mut forged_custom = base.clone();
    let glyph_target = format!("{DIR}/glyph-0.px");
    let Entry::File(mut glyph_bytes) = forged_custom.entry(&glyph_target).unwrap().clone() else {
        panic!("expected file");
    };
    let old_sha = golden::digest(&glyph_bytes);
    glyph_bytes[PX_HEADER_BYTES] ^= 0xFF;
    let new_sha = golden::digest(&glyph_bytes);
    forged_custom.insert(&glyph_target, Entry::File(glyph_bytes));
    let manifest_text = forged_custom
        .text(MANIFEST_PATH)
        .unwrap()
        .replace(&old_sha, &new_sha);
    forged_custom.insert(MANIFEST_PATH, Entry::File(manifest_text.into_bytes()));
    let (found, count) = problems(&forged_custom);
    assert_eq!(count, 27);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0].contains("bytes differ from in-memory"),
        "{found:?}"
    );

    // Extra untracked/unlisted file in trusted asset directory.
    let mut with_extra = base.clone();
    with_extra.insert(&format!("{DIR}/extra.px"), Entry::File(vec![0; 16]));
    let (found, _) = problems(&with_extra);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0].contains("is not listed in MANIFEST.toml"),
        "{found:?}"
    );

    // LICENSE drift vs repository root LICENSE.
    let mut bad_license = base;
    let changed = b"Different license\n".to_vec();
    bad_license.insert(LICENSE_PATH, Entry::File(changed));
    let (found, _) = problems(&bad_license);
    assert!(
        found
            .iter()
            .any(|msg| msg.contains("differs from repository root LICENSE")),
        "{found:?}"
    );
}

#[test]
fn update_and_verify_roundtrip_and_detect_drift_on_disk() {
    let root = scratch("roundtrip");
    fs::write(root.join(LICENSE_FILE), b"MIT License\n").unwrap();

    let fake_text_writer = |root: &Path, cmd: &Cmd| -> Result<(), String> {
        assert_eq!(
            cmd.args,
            [
                "test",
                "--locked",
                "--manifest-path",
                "framework/Cargo.toml",
                "-p",
                "kosmo-text",
                "--features",
                "trusted-asset-gen",
                "--test",
                "trusted_assets",
                "--",
                "--ignored",
                "--exact",
                "write_trusted_label_assets",
            ]
        );
        let staging = root.join(STAGING_DIR);
        for spec in SPECS.iter().filter(|s| s.generator == GENERATOR_TEXT) {
            fs::write(staging.join(spec.file), fake_px(*spec, 0xAB))
                .map_err(|error| error.to_string())?;
        }
        Ok(())
    };

    assert_eq!(update_with(&root, fake_text_writer), Ok(()));
    assert_eq!(verify_with(&root, fake_text_writer), Ok(()));

    // Mutate one committed file and ensure --verify catches it.
    let status_path = root.join(DIR).join("status-unknown.px");
    let mut bytes = fs::read(&status_path).unwrap();
    bytes[PX_HEADER_BYTES] ^= 1;
    fs::write(&status_path, bytes).unwrap();
    let err = verify_with(&root, fake_text_writer).unwrap_err();
    assert!(
        err.contains("status-unknown.px: committed bytes differ"),
        "{err}"
    );

    // Restore via update and add an extra file.
    assert_eq!(update_with(&root, fake_text_writer), Ok(()));
    fs::write(root.join(DIR).join("stale.px"), b"stale").unwrap();
    let err = verify_with(&root, fake_text_writer).unwrap_err();
    assert!(err.contains("stale.px: unexpected extra file"), "{err}");

    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn the_trusted_assets_of_this_repository_pass_and_keep_git_attributes() {
    let tree = Tree::load(&repo::root()).expect("the repository is a Git working copy");
    let (found, count) = problems(&tree);
    assert_eq!(found, Vec::<String>::new());
    assert_eq!(count, SPECS.len());

    let mut facts = Facts::new();
    assert_eq!(
        golden::report(
            &tree,
            &golden::SETS,
            Some(&crate::assets::FONTS),
            true,
            &mut facts
        ),
        Ok(())
    );
    // The bytes of the goldens change with every golden that is drawn anew,
    // and the number of fonts is that of their own manifest.
    facts.retain(|(key, _)| !key.ends_with("golden_bytes") && key != "fonts");
    assert_eq!(
        facts,
        [
            ("goldens".to_string(), "131".to_string()),
            ("trusted_assets".to_string(), "27".to_string()),
        ]
    );

    let mut paths = vec![MANIFEST_PATH.to_string(), LICENSE_PATH.to_string()];
    for spec in SPECS {
        paths.push(format!("{DIR}/{}", spec.file));
    }
    let mut git = std::process::Command::new("git");
    for variable in repo::REDIRECTS {
        git.env_remove(variable);
    }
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
        let expected = if path == MANIFEST_PATH {
            [("text", "set"), ("eol", "lf")]
        } else {
            [("text", "unset"), ("merge", "unset")]
        };
        for (attribute, wanted) in expected {
            assert_eq!(value(attribute), wanted, "{path}: {attribute}");
        }
    }
}
