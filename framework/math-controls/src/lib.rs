//! The math controls of kosmo's framework, on the editing structure and
//! the versions of `kosmo-math-model` and the control interface of
//! `kosmo-ui`. The crate holds no control yet: the one-line formula
//! editing control and the result view are planned here.
//!
//! The formula editing control will show the editing structure that the
//! application's model holds and turn the commands of key presses into
//! messages of editing operations, keeping no copy of the structure. The
//! result view will show the display value of a result slot. The crate
//! depends on neither the job layer `kosmo-jobs` nor kalyx, not even
//! through other crates, which the layout step of `cargo xtask check`
//! checks.

#![forbid(unsafe_code)]
