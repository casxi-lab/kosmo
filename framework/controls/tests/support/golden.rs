//! The goldens of `kosmo-controls`: for the scene of each control, a
//! layout tree golden and a pixel golden, the comparison of a layout or a
//! drawing with its golden, and the writer of the goldens.
//!
//! The scene of the kind `<kind>` has the layout tree golden
//! `layout-<kind>`, the file `tests/golden/layout-<kind>.tree`, which holds
//! the layout tree of the first round's layout pass as `LayoutTree::text`
//! writes it, and the pixel golden `<kind>`, the file
//! `tests/golden/<kind>.px`, which holds the round's frame drawn on its
//! canvas as [`draw`](super::draw) encodes it. `cargo xtask golden` runs the
//! writers and lists the digests of the files in `tests/golden/MANIFEST`;
//! the other tests only read the goldens.

use std::fs;

use super::{Case, Checked, HEADER, SCENES, failed, font_set, lay_out_and_draw, scene};

/// The directory of the goldens.
pub const GOLDENS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden");

/// The directory, in the workspace's default build directory `target/`,
/// into which `cargo xtask golden --verify` writes the goldens again.
pub const REDRAWN: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../target/golden/kosmo-controls"
);

/// The prefix of the name of a layout tree golden.
const TREE: &str = "layout-";

/// The name of the layout tree golden of `case`.
pub fn tree_name(case: &Case) -> String {
    format!("{TREE}{}", case.kind)
}

/// The names of the goldens: for each scene, in order, its layout tree
/// golden and its pixel golden.
pub fn names() -> Vec<String> {
    SCENES
        .iter()
        .flat_map(|case| [tree_name(case), case.kind.to_string()])
        .collect()
}

/// The file of the golden `name` in `dir`: `<name>.tree` for a layout
/// tree golden and `<name>.px` for a pixel golden.
pub fn file_in(dir: &str, name: &str) -> String {
    let extension = if name.starts_with(TREE) { "tree" } else { "px" };
    format!("{dir}/{name}.{extension}")
}

/// Compares the layout tree `laid`, as text, with `golden`, the golden
/// `name`, byte for byte. A difference fails with the first line that
/// differs, its number from 1 and the line in both.
pub fn compare(name: &str, golden: &[u8], laid: &str) -> Checked {
    if golden == laid.as_bytes() {
        return Ok(());
    }
    let golden = String::from_utf8_lossy(golden);
    let mut old = golden.split_inclusive('\n');
    let mut new = laid.split_inclusive('\n');
    for number in 1.. {
        match (new.next(), old.next()) {
            (Some(a), Some(b)) if a == b => {}
            (a, b) => {
                let shown = |line: Option<&str>| {
                    line.map_or("the end".to_string(), |line| format!("{line:?}"))
                };
                return Err(format!(
                    "{name}: line {number} is {} laid out and {} in the golden",
                    shown(a),
                    shown(b)
                ));
            }
        }
    }
    Ok(())
}

/// Compares the encoding `drawn` of a canvas `width` pixels wide with
/// `golden`, the golden `name`, byte for byte. A difference fails with the
/// first pixel that differs, its position and its bytes in both, or with
/// the lengths when one encoding is the start of the other.
pub fn compare_pixels(name: &str, width: u32, golden: &[u8], drawn: &[u8]) -> Checked {
    if golden == drawn {
        return Ok(());
    }
    let Some(at) = golden.iter().zip(drawn).position(|(a, b)| a != b) else {
        let (drawn, golden) = (drawn.len(), golden.len());
        return Err(format!(
            "{name}: {drawn} bytes drawn, but the golden has {golden}"
        ));
    };
    let Some(offset) = at.checked_sub(HEADER) else {
        return Err(format!(
            "{name}: byte {at} of the description differs from the golden's"
        ));
    };
    let stride = width as usize * 4;
    let (x, y) = ((offset % stride) / 4, offset / stride);
    let pixel = |bytes: &[u8]| {
        let start = HEADER + y * stride + x * 4;
        match bytes.get(start..start + 4) {
            Some(pixel) => format!("{pixel:02x?}"),
            None => "cut off".to_string(),
        }
    };
    let (new, old) = (pixel(drawn), pixel(golden));
    Err(format!(
        "{name}: pixel ({x}, {y}) is {new} drawn and {old} in the golden"
    ))
}

/// The golden `name` matches its file in the golden directory byte for
/// byte: the layout tree or the drawing of the scene of a control. The
/// goldens step of `cargo xtask check` finds the goldens that the tests
/// refer to by the calls of this function with a string literal.
pub fn matches_golden(name: &str) -> Checked {
    matches_file_in(GOLDENS, name)
}

/// The golden `name`, its scene laid out and drawn alone through a new
/// font set, matches its file in `dir` byte for byte.
pub fn matches_file_in(dir: &str, name: &str) -> Checked {
    let kind = name.strip_prefix(TREE).unwrap_or(name);
    let case = scene(kind)?;
    let (laid, drawn) = lay_out_and_draw(case, &mut font_set()?)?;
    let path = file_in(dir, name);
    let golden = fs::read(&path).map_err(|error| format!("{path}: {error}"))?;
    if name.starts_with(TREE) {
        compare(name, &golden, &laid.text())
    } else {
        compare_pixels(name, case.width, &golden, &drawn)
    }
}

/// Writes the two goldens of each scene into `dir`, each scene laid out
/// and drawn through a new font set.
pub fn write(dir: &str) -> Checked {
    fs::create_dir_all(dir).map_err(failed)?;
    for case in &SCENES {
        let (laid, drawn) = lay_out_and_draw(case, &mut font_set()?)?;
        fs::write(file_in(dir, &tree_name(case)), laid.text()).map_err(failed)?;
        fs::write(file_in(dir, case.kind), drawn).map_err(failed)?;
    }
    Ok(())
}
