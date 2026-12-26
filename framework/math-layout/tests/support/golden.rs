//! The layout tree goldens of `kosmo-math-layout`: each formula of
//! [`FORMULAS`] in one line and each of [`FITTED`] in its width, set at 16
//! pixels with the font of the tests.
//!
//! The golden `<name>` is the file `tests/golden/<name>.tree`, which holds
//! the boxes of the formula as `MathBoxes::text` writes them, and for one in a
//! width a last line that says how it fits. `cargo xtask
//! golden` runs the writer and lists the digests of the files in
//! `tests/golden/MANIFEST`; the other tests only read the goldens.

use std::fmt::Display;
use std::fs;

use kosmo_math_layout::{MathSizes, fit, layout};
use kosmo_math_model::presentation::PresentationTree;
use kosmo_math_model::{EditBuffer, Start};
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

/// A line of text whose formula is set in a width.
pub struct FittedLine {
    /// The name of the golden.
    pub name: &'static str,
    /// The line.
    pub line: &'static str,
    /// The width, in 1/64 pixel.
    pub width: i32,
}

/// Twelve terms, a little more than 1,255 pixels in one line.
const LONG_SUM: &str = "x^11 + 10000019*x^10 - 20000003*x^9 + 30000001*x^8 - 40000003*x^7 \
     + 50000017*x^6 - 60000011*x^5 + 70000027*x^4 - 80000023*x^3 + 90000049*x^2 \
     - 10000079*x + 12345678";

/// How wide [`LONG_SUM`] is in one line.
const LONG_SUM_WIDTH: i32 = 80360;

/// The formulas that are set in a width.
pub const FITTED: [FittedLine; 8] = [
    fitted_line("long-sum-2400", LONG_SUM, 2400 * 64),
    fitted_line("long-sum-1080", LONG_SUM, 1080 * 64),
    fitted_line("long-sum-480", LONG_SUM, 480 * 64),
    fitted_line("long-sum-exact", LONG_SUM, LONG_SUM_WIDTH),
    fitted_line("long-sum-one-less", LONG_SUM, LONG_SUM_WIDTH - 64),
    // Narrower than a number of eight digits, also when it is smaller.
    fitted_line("long-sum-narrow", LONG_SUM, 40 * 64),
    fitted_line("long-fraction-smaller", LONG_FRACTION, 220 * 64),
    fitted_line("long-root-smaller", LONG_ROOT, 150 * 64),
];

/// Wider than 220 pixels, and narrower one size smaller.
const LONG_FRACTION: &str = "(1000003*x^2 + 2000003*x + 3000017)/(x + 1)";

/// Wider than 150 pixels in both sizes.
const LONG_ROOT: &str = "sqrt(1000003*x^2 + 2000003*x + 3000017)";

const fn fitted_line(name: &'static str, line: &'static str, width: i32) -> FittedLine {
    FittedLine { name, line, width }
}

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

/// The tree of `line`.
pub fn tree_of(line: &str) -> Result<PresentationTree, String> {
    let mut buffer = EditBuffer::new();
    buffer.insert_text(line).map_err(failed)?;
    let snapshot = buffer.snapshot();
    Ok(PresentationTree::of_line(&snapshot.content(), Start::Input))
}

/// The boxes of `line` in its width as text, with a line that says whether it is
/// smaller and whether it is wider than its width.
pub fn fitted(line: &FittedLine) -> Result<String, String> {
    let mut font = Font::default();
    let sizes = MathSizes::scaled(SIZE, &font);
    let tree = tree_of(line.line)?;
    let width = Fx::from_units(line.width);
    let set = fit(&[&tree], sizes, width, &mut font, &[]).map_err(failed)?;
    let [boxes] = &set.formulas[..] else {
        return Err("one formula".into());
    };
    let (text, smaller, wider) = (boxes.text(), set.is_smaller, set.is_wider);
    let width = line.width;
    Ok(format!(
        "{text}fit {width} smaller {smaller} wider {wider}\n"
    ))
}

/// The text of the golden `name`.
fn text_of(name: &str) -> Result<String, String> {
    if let Some(formula) = FORMULAS.iter().find(|formula| formula.name == name) {
        return laid_out(formula);
    }
    let line = FITTED.iter().find(|line| line.name == name);
    fitted(line.ok_or_else(|| format!("no formula is named {name}"))?)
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
    let laid = text_of(name)?;
    let path = file_in(GOLDENS, name);
    let golden = fs::read_to_string(&path).map_err(|error| format!("{path}: {error}"))?;
    compare(name, &golden, &laid)
}

/// Writes the golden of each formula into `dir`.
pub fn write(dir: &str) -> Checked {
    fs::create_dir_all(dir).map_err(failed)?;
    let names = FORMULAS.iter().map(|formula| formula.name);
    for name in names.chain(FITTED.iter().map(|line| line.name)) {
        fs::write(file_in(dir, name), text_of(name)?).map_err(failed)?;
    }
    Ok(())
}
