//! Shared support modules for `kosmo-server` golden and trusted-presentation
//! integration tests.

pub mod golden;
pub mod harness;
pub mod scenes;

/// Result type returned by golden and scene helpers.
pub type Checked<T = ()> = Result<T, String>;

/// Formats a debug error into a string for [`Checked`].
pub fn failed(error: impl std::fmt::Debug) -> String {
    format!("{error:?}")
}
