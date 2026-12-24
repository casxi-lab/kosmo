//! The layout tree goldens of `kosmo-math-layout`: each formula of
//! [`FORMULAS`], set at 16 pixels with the font of the tests.
//!
//! The golden `<name>` is the file `tests/golden/<name>.tree`, which holds
//! the boxes of the formula as `MathBoxes::text` writes them. `cargo xtask
//! golden` runs the writer and lists the digests of the files in
//! `tests/golden/MANIFEST`; the other tests only read the goldens.

use std::fmt::Display;
use std::fs;

use kosmo_math_layout::{MathSizes, layout};
use kosmo_math_model::presentation::PresentationTree;
use kosmo_types::Fx;

use super::Checked;
use super::font::Font;
use super::formulas::{FORMULAS, Formula};

/// The directory of the goldens.
pub const GOLDENS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden");

/// The directory, in the workspace's default build directory `target/`,
/// into which `cargo xtask golden --verify` writes the goldens again.
pub const REDRAWN: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../target/golden/kosmo-math-layout"
);

/// The size of the formulas, 16 pixels.
const SIZE: Fx = Fx::from_units(1024);

fn failed(error: impl Display) -> String {
    error.to_string()
}

fn file_in(dir: &str, name: &str) -> String {
    format!("{dir}/{name}.tree")
}

/// The boxes of `formula` as text.
pub fn laid_out(formula: &Formula) -> Result<String, String> {
    let mut font = Font::default();
    let sizes = MathSizes::scaled(SIZE, &font);
    let tree = PresentationTree::new((formula.tree)());
    let boxes = layout(&tree, sizes, &mut font, None).map_err(failed)?;
    Ok(boxes.text())
}

/// Compares the text `laid` of the golden `name` with its file `golden`. A
/// difference fails with the first line that differs, in both.
pub fn compare(name: &str, golden: &str, laid: &str) -> Checked {
    if golden == laid {
        return Ok(());
    }
    let mut old = golden.split_inclusive('\n');
    let mut new = laid.split_inclusive('\n');
    let mut number = 1;
    loop {
        match (new.next(), old.next()) {
            (Some(one), Some(other)) if one == other => number += 1,
            (one, other) => {
                let shown =
                    |line: Option<&str>| line.map_or("the end".into(), |line| format!("{line:?}"));
                return Err(format!(
                    "{name}: line {number} is {} laid out and {} in the golden",
                    shown(one),
                    shown(other)
                ));
            }
        }
    }
}

/// The formula `name` matches its golden byte for byte. The goldens step of
/// `cargo xtask check` finds the goldens that the tests refer to by the
/// calls of this function with a string literal.
pub fn matches_golden(name: &str) -> Checked {
    let formula = FORMULAS
        .iter()
        .find(|formula| formula.name == name)
        .ok_or_else(|| format!("no formula is named {name}"))?;
    let path = file_in(GOLDENS, name);
    let golden = fs::read_to_string(&path).map_err(|error| format!("{path}: {error}"))?;
    compare(name, &golden, &laid_out(formula)?)
}

/// Writes the golden of each formula into `dir`.
pub fn write(dir: &str) -> Checked {
    fs::create_dir_all(dir).map_err(failed)?;
    for formula in &FORMULAS {
        fs::write(file_in(dir, formula.name), laid_out(formula)?).map_err(failed)?;
    }
    Ok(())
}
