//! The font assets of `kosmo-text`, which the goldens step of
//! `cargo xtask check` compares with their asset manifest.
//!
//! The asset directory holds the fonts that kosmo bundles, each in a
//! directory of its own with its license file, and the asset manifest
//! `MANIFEST.toml`. The manifest has one `[[font]]` table for each font,
//! sorted by `file`, with the fields of [`Font`]; its paths are relative to
//! the asset directory. The check reads only tracked files and adds every
//! problem it finds to those of the goldens step:
//!
//! - the manifest lists at least one font, each once, sorted and in a
//!   directory of the asset directory, with digests of 64 lowercase
//!   hexadecimal digits, the license [`LICENSE`], a license file named
//!   [`LICENSE_FILE`] in the directory of the font and a source of each of
//!   the two files, an upstream commit, a version and a role;
//! - the asset directory holds, besides the manifest, exactly the files that
//!   the manifest lists, as regular files, each with the SHA-256 digest that
//!   the manifest lists for it and each font with its size;
//! - each license file has the title line of the license, and the copyright
//!   notice before that line reserves exactly the font names that the
//!   manifest lists, or none;
//! - no tracked font lies outside the asset directory.
//!
//! Which fonts kosmo bundles is written in the manifest alone, and nothing
//! in this check counts or names them. Another font is a design change: a
//! test of this module keeps the manifest as it is, and review guards both.

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use serde::Deserialize;
use toml::Spanned;

use crate::deps::FONT_EXTENSIONS;
use crate::golden::{self, Problems};
use crate::layout;
use crate::repo::{self, Entry, Tree};

/// A directory of font assets with its manifest.
#[derive(Debug, Clone, Copy)]
pub struct Assets {
    /// The asset directory.
    pub dir: &'static str,
}

/// The font assets of `kosmo-text`.
pub const FONTS: Assets = Assets {
    dir: "framework/text/assets/fonts",
};

/// The file name of the manifest in the asset directory.
pub const MANIFEST: &str = "MANIFEST.toml";

/// The license of every bundled font.
pub const LICENSE: &str = "OFL-1.1";

/// The file name of the license file of every bundled font, whatever its
/// name was where it was taken from.
pub const LICENSE_FILE: &str = "OFL.txt";

/// The title of the license in its original text. The copyright notice of
/// the font is what comes before this line.
const LICENSE_TITLE: &str = "SIL OPEN FONT LICENSE Version 1.1 - 26 February 2007";

/// The words, in lowercase, with which a copyright notice reserves font
/// names under the license: "with Reserved Font Name" and the names.
const RESERVED: &str = "reserved font name";

/// What separates the reserved names of a copyright notice, besides the word
/// "and". A colon before them and a full stop after one belong to no name.
const BETWEEN_NAMES: [char; 7] = [
    ',', '"', '\'', '\u{201c}', '\u{201d}', '\u{2018}', '\u{2019}',
];

/// The asset manifest.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    font: Vec<Spanned<Font>>,
}

/// A font of the asset manifest.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct Font {
    /// The path of the font in the asset directory.
    file: String,
    /// Its size in bytes.
    bytes: u64,
    /// Its SHA-256 digest, in 64 lowercase hexadecimal digits.
    sha256: String,
    /// Where it was taken from: the repository, the commit and the path, or
    /// the address of the release file.
    source: String,
    /// The commit of the font's own repository that the file was built from.
    upstream: String,
    /// The version of the font.
    version: String,
    /// What kosmo uses the font for.
    role: String,
    /// Its license, [`LICENSE`].
    license: String,
    /// The path of its license file in the asset directory, in the
    /// directory of the font and named [`LICENSE_FILE`].
    license_file: String,
    /// The SHA-256 digest of the license file.
    license_sha256: String,
    /// Where the license file was taken from: the repository, the commit and
    /// the path.
    license_source: String,
    /// The font names that the copyright notice of the license file
    /// reserves, none when it reserves none.
    reserved_names: Vec<String>,
}

/// A file that the manifest lists: the line of its font, its digest and,
/// for a font, its size.
struct Listed {
    line: usize,
    sha256: String,
    bytes: Option<u64>,
}

/// Whether `path` is a font file, by its extension in any letter case.
fn is_font(path: &str) -> bool {
    layout::file_name(path)
        .rsplit_once('.')
        .is_some_and(|(_, extension)| {
            FONT_EXTENSIONS
                .iter()
                .any(|font| extension.eq_ignore_ascii_case(font))
        })
}

/// Whether `path` is a path relative to the asset directory: parts that are
/// neither empty nor `.` or `..`, separated by `/`.
fn is_relative(path: &str) -> bool {
    !path.contains('\\')
        && path
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

/// The fonts of the manifest at `path` in `tree`, with the line of the
/// table of each; `None`, with the problem, when the manifest is missing or
/// cannot be read.
fn read(tree: &Tree, path: &str, problems: &mut Problems) -> Option<Vec<(usize, Font)>> {
    let text = match tree.entry(path) {
        None => {
            let message = "is missing; the asset manifest lists the bundled fonts";
            problems.add(path, 0, message.to_string());
            return None;
        }
        Some(Entry::File(bytes)) => match std::str::from_utf8(bytes) {
            Ok(text) => text,
            Err(_) => {
                problems.add(path, 0, "is not UTF-8".to_string());
                return None;
            }
        },
        Some(_) => {
            problems.add(path, 0, "is not a regular file".to_string());
            return None;
        }
    };
    match toml::from_str::<Manifest>(text) {
        Ok(manifest) => Some(
            manifest
                .font
                .into_iter()
                .map(|font| (layout::line_of(text, font.span().start), font.into_inner()))
                .collect(),
        ),
        Err(error) => {
            let line = error
                .span()
                .map_or(0, |span| layout::line_of(text, span.start));
            problems.add(path, line, error.message().to_string());
            None
        }
    }
}

/// What is wrong with the reserved names of `font` for the bytes `license`
/// of its license file: the file has no title line of the license, the
/// manifest lists a name that the notice before that line does not reserve,
/// or the notice reserves a name that the manifest does not list.
///
/// A sentence of the notice reserves the names after the words "Reserved
/// Font Name", unless "no" or "without" comes right before them. Whatever
/// else stands there counts as a name and a sentence without one is a
/// problem, so a notice in other words is reported and not passed over.
fn reserved_names_problem(font: &Font, license: &[u8]) -> Option<String> {
    let (file, license_file) = (&font.file, &font.license_file);
    let text = String::from_utf8_lossy(license);
    let Some(end) = text.lines().position(|line| line == LICENSE_TITLE) else {
        return Some(format!(
            "the license file `{license_file}` of `{file}` has no line `{LICENSE_TITLE}`, as the original text of {LICENSE} has"
        ));
    };
    // A sentence may break its lines anywhere, so they are joined, and may
    // leave out its full stop before a blank line or the next notice.
    let mut notice = String::new();
    for line in text.lines().take(end).map(str::trim) {
        if line.is_empty() || line.to_ascii_lowercase().starts_with("copyright") {
            notice.push_str(". ");
        }
        for word in line.split_whitespace() {
            notice.push_str(word);
            notice.push(' ');
        }
    }
    let mut reserved: Vec<&str> = Vec::new();
    for sentence in notice.split(". ") {
        // ASCII letters keep their length in lowercase, so the places of
        // the words are the same.
        let lowercase = sentence.to_ascii_lowercase();
        for (at, words) in lowercase.match_indices(RESERVED) {
            let before = lowercase[..at].split_whitespace().next_back();
            let before = before.map(|word| word.trim_matches(|c: char| !c.is_alphanumeric()));
            if matches!(before, Some("no" | "without")) {
                continue;
            }
            let names = &sentence[at + words.len()..];
            let names = names.strip_prefix(['s', 'S']).unwrap_or(names);
            let count = reserved.len();
            reserved.extend(
                names
                    .split(BETWEEN_NAMES)
                    .flat_map(|names| names.split(" and "))
                    .map(|name| name.trim_matches([' ', ':', '.']))
                    .filter(|name| !name.is_empty()),
            );
            if reserved.len() == count {
                return Some(format!(
                    "the copyright notice of `{license_file}` of `{file}` has the words `Reserved Font Name` without a name after them"
                ));
            }
        }
    }
    for name in &font.reserved_names {
        let count = reserved.len();
        reserved.retain(|reserved| reserved != name);
        if reserved.len() == count {
            return Some(format!(
                "the manifest lists the reserved name `{name}` for `{file}`, which the copyright notice of `{license_file}` does not reserve"
            ));
        }
    }
    reserved.first().map(|name| {
        format!(
            "the copyright notice of `{license_file}` reserves `{name}`, which the manifest does not list for `{file}`"
        )
    })
}

/// Checks the font `font` on `line` of the manifest at `path` and adds its
/// files to `listed`.
fn check_font(
    path: &str,
    (line, font): &(usize, Font),
    listed: &mut BTreeMap<String, Listed>,
    problems: &mut Problems,
) {
    let (line, file) = (*line, font.file.as_str());
    if !is_relative(file) {
        let message = format!("`{file}` is not a path relative to the asset directory");
        problems.add(path, line, message);
        return;
    }
    if !is_font(file) || file.split('/').count() != 2 {
        let message = format!("`{file}` is not a font in a directory of the asset directory");
        problems.add(path, line, message);
    }
    for (field, digest) in [
        ("sha256", &font.sha256),
        ("license-sha256", &font.license_sha256),
    ] {
        if !golden::is_digest(digest) {
            let message = format!(
                "the {field} of `{file}`, `{digest}`, is not 64 lowercase hexadecimal digits"
            );
            problems.add(path, line, message);
        }
    }
    if font.license != LICENSE {
        let message = format!(
            "the license of `{file}` is `{}`; kosmo bundles only unmodified {LICENSE} fonts",
            font.license
        );
        problems.add(path, line, message);
    }
    let license_file = font.license_file.as_str();
    if !is_relative(license_file)
        || license_file == file
        || repo::parent(license_file) != repo::parent(file)
    {
        let message = format!(
            "the license file `{license_file}` of `{file}` is not another file in the directory of the font"
        );
        problems.add(path, line, message);
    }
    if layout::file_name(license_file) != LICENSE_FILE {
        let message = format!(
            "the license file `{license_file}` of `{file}` is not named {LICENSE_FILE}, as every bundled license file is"
        );
        problems.add(path, line, message);
    }
    let fields = [
        ("source", &font.source),
        ("upstream", &font.upstream),
        ("version", &font.version),
        ("role", &font.role),
        ("license-source", &font.license_source),
    ];
    for (field, value) in fields {
        if value.trim().is_empty() {
            problems.add(path, line, format!("the {field} of `{file}` is empty"));
        }
    }
    let files = [
        (file, &font.sha256, Some(font.bytes)),
        (license_file, &font.license_sha256, None),
    ];
    for (file, sha256, bytes) in files {
        if !is_relative(file) {
            continue;
        }
        if let Some(first) = listed.get(file) {
            let message = format!("`{file}` is listed twice, first on line {}", first.line);
            problems.add(path, line, message);
            continue;
        }
        let entry = Listed {
            line,
            sha256: sha256.clone(),
            bytes,
        };
        listed.insert(file.to_string(), entry);
    }
}

/// Checks the asset directory of `assets` in `tree` against its manifest,
/// and that no tracked font lies outside it. A manifest that is missing or
/// cannot be read is reported alone, and the directory is not compared with
/// it. Returns how many fonts the manifest lists.
pub fn check(tree: &Tree, assets: &Assets, problems: &mut Problems) -> usize {
    let dir = assets.dir;
    for (path, _) in tree.entries() {
        if is_font(path) && !repo::is_within(path, dir) {
            let message = format!("is a font outside {dir}, the only place for bundled fonts");
            problems.add(path, 0, message);
        }
    }
    let manifest = format!("{dir}/{MANIFEST}");
    let Some(fonts) = read(tree, &manifest, problems) else {
        return 0;
    };
    if fonts.is_empty() {
        problems.add(&manifest, 0, "lists no font".to_string());
    }
    let mut listed = BTreeMap::new();
    let mut last: Option<&str> = None;
    for font in &fonts {
        let (line, file) = (font.0, font.1.file.as_str());
        if let Some(before) = last.filter(|before| *before > file) {
            let message = format!("`{file}` follows `{before}`; the fonts are sorted by `file`");
            problems.add(&manifest, line, message);
        }
        last = Some(file);
        check_font(&manifest, font, &mut listed, problems);
    }
    for (path, entry) in tree.entries() {
        let Some(file) = path
            .strip_prefix(dir)
            .and_then(|rest| rest.strip_prefix('/'))
        else {
            continue;
        };
        if path == manifest {
            continue;
        }
        let Some(expected) = listed.get(file) else {
            let message = format!(
                "is not listed in {MANIFEST}; the asset directory holds only the manifest and the files it lists"
            );
            problems.add(path, 0, message);
            continue;
        };
        let Entry::File(bytes) = entry else {
            problems.add(path, 0, "is not a regular file".to_string());
            continue;
        };
        let actual = golden::digest(bytes);
        if actual != expected.sha256 {
            let message = format!(
                "SHA-256 {actual} differs from {}, which {MANIFEST} lists; bundled fonts and their license files are unmodified",
                expected.sha256
            );
            problems.add(path, 0, message);
        }
        if let Some(size) = expected.bytes.filter(|size| *size != bytes.len() as u64) {
            let message = format!("is {} bytes; {MANIFEST} lists {size}", bytes.len());
            problems.add(path, 0, message);
        }
    }
    for (file, expected) in &listed {
        if tree.entry(&format!("{dir}/{file}")).is_none() {
            let message = format!("`{file}` has no file");
            problems.add(&manifest, expected.line, message);
        }
    }
    for (line, font) in &fonts {
        // A license file that is missing or changed is reported above.
        if let Some(Entry::File(bytes)) = tree.entry(&format!("{dir}/{}", font.license_file))
            && golden::digest(bytes) == font.license_sha256
            && let Some(message) = reserved_names_problem(font, bytes)
        {
            problems.add(&manifest, *line, message);
        }
    }
    fonts.len()
}
