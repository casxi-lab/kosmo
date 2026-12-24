//! Helpers of the integration tests.

#[path = "../../src/tests/font.rs"]
pub mod font;
pub mod formulas;
pub mod golden;

/// What a check of a golden gives: nothing, or what went wrong.
pub type Checked = Result<(), String>;
