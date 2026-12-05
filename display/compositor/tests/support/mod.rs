//! Test support for pixel goldens of `kosmo-compositor`.

pub mod golden;
pub mod scenes;

use std::fmt::Debug;

/// Result type returned by golden tests.
pub type Checked<T = ()> = Result<T, String>;

/// Converts any debuggable error into a test failure message.
pub fn failed(error: impl Debug) -> String {
    format!("{error:?}")
}
