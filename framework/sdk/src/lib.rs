//! The SDK facade of kosmo: the framework libraries and the shared types of
//! `display/` that the `kosmo` program and applications build on,
//! re-exported as modules under their own names.
//!
//! The facade is unstable and is not published: its modules can change in
//! any version, and it is not on crates.io. It only re-exports, so each
//! module is documented in the crate it comes from:
//!
//! - [`kosmo_types`]: the shared types of the display stack and the
//!   framework: fixed-point geometry, logical time, focus generations and
//!   epochs, key events, pixel formats, buffer descriptions and damage
//!   regions;
//! - [`kosmo_math_model`]: the editing structure of one-line formula input,
//!   the versions of results and the display model of exact results;
//! - [`kosmo_jobs`]: the job layer, which runs computations as versioned
//!   jobs, with its host stub and its controllable backend;
//! - [`kosmo_render`]: display lists, the renderer interface and the
//!   rasterizer on vello_cpu;
//! - [`kosmo_text`]: the bundled fonts with their bytes, the font set,
//!   shaping, line breaking, the glyphs and values of the math font and the
//!   glyph cache;
//! - [`kosmo_platform`]: the platform interface, with AccessKit
//!   re-exported;
//! - [`kosmo_client`]: the client transport port (`ClientTransport`),
//!   in-process channel transport, host Unix-socket and shared-memory
//!   transport, and stateful display protocol [`ClientSession`](kosmo_client::ClientSession);
//! - [`kosmo_math_kalyx`]: formula conversion into the text that kalyx
//!   reads, the reading of kalyx's output lines and the kalyx runner of the
//!   job layer;
//! - [`kosmo_ui`]: the framework core: the control tree with its passes,
//!   rounds and their shell, the execution port, result slots, timers,
//!   dispatch, key bindings, layout and the drawing pass;
//! - [`kosmo_backend_headless`]: the headless backend of the platform
//!   interface, without threads, with a virtual clock that only its driver
//!   advances;
//! - [`kosmo_backend_display`]: the display server backend of the platform
//!   interface, driving [`kosmo_client`] over any `ClientTransport`;
//! - [`kosmo_controls`]: the basic controls, labels, lists, scroll views
//!   and stacks;
//! - [`kosmo_math_controls`]: the formula editing control and the result
//!   view;
//! - [`kosmo_scratchpad`]: the Scratchpad, with its history of submissions
//!   and the reuse of their inputs and results;
//! - `kosmo_testkit`, only with the feature `call-probes`: the test support
//!   of the framework, with the script runner, pixel digests, queries of
//!   accessibility trees and call probes.
//!
//! The signatures of the framework core name types of `kosmo-render`,
//! `kosmo-text`, `kosmo-platform` and `kosmo-types`, so the facade
//! re-exports those crates as well; no framework crate changes its
//! interface for the facade.
//!
//! It is the only facade crate of the framework (alongside the exported
//! client library `kosmo-client`), so first-party applications in `desktop/`
//! reach the framework only through it. Their tests do so too, through its
//! two features, which are off by default and which only the command line
//! turns on, directly or through the feature of the same name of a crate
//! that depends on the facade:
//!
//! - `call-probes` turns on the call probes of the framework crates that
//!   have them, those of `kosmo-testkit` among them, and the optional
//!   dependency on `kosmo-testkit`, which the facade then re-exports, for
//!   tests that run event scripts, query accessibility trees or check call
//!   relations;
//! - `test-hooks` turns on the test hooks of the headless and display server
//!   backends.
//!
//! An SDK interface of its own, with its contracts, is planned; until then
//! the facade adds nothing to what it re-exports.
//!
//! ```
//! use kosmo_sdk::kosmo_math_kalyx::convert;
//! use kosmo_sdk::kosmo_scratchpad::Scratchpad;
//!
//! let mut pad = Scratchpad::new();
//! pad.insert_text("1/3+1/6")?;
//! assert_eq!(convert(&pad.line().snapshot())?, "1/3+1/6");
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

#![forbid(unsafe_code)]

pub use kosmo_backend_display;
pub use kosmo_backend_headless;
pub use kosmo_client;
pub use kosmo_controls;
pub use kosmo_jobs;
pub use kosmo_math_controls;
pub use kosmo_math_kalyx;
pub use kosmo_math_model;
pub use kosmo_platform;
pub use kosmo_render;
pub use kosmo_scratchpad;
#[cfg(feature = "call-probes")]
pub use kosmo_testkit;
pub use kosmo_text;
pub use kosmo_types;
pub use kosmo_ui;
