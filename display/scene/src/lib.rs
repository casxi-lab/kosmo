//! The view tree of kosmo's display server, one of the pure cores of its
//! trusted core: the outputs, their five layers, the views placed in them
//! with their rectangles, and the stacking order within each layer.
//!
//! The window policy decides where views go; the view tree does not decide
//! placement, it carries out the decisions that keep to the placement
//! constraints and rejects the others, leaving its state unchanged. The
//! outer layer of the server registers views as clients create them,
//! turns each decision of the policy into an [`Input`], passes it to
//! [`ViewTree::step`] and counts the rejections that come back. The
//! compositor and the other modules of the server read the tree only
//! through queries of `&self`: the scene of an output, hit tests and
//! occlusion.
//!
//! - Layers: every output has the five [`Layer`]s, from the bottom
//!   background, application, shell, overlay and trusted. A view of a
//!   higher layer is above every view of a lower one; a stacking-order
//!   decision orders the views of one layer.
//! - Placement constraints: application views go only into the application
//!   layer and the shell's views only into the shell layer ([`ViewKind`]).
//!   The background and overlay layers take no views yet, and the trusted
//!   layer never takes a view of a session.
//! - Geometry: whole pixels in the coordinates of an output, with the
//!   origin at its top-left pixel. A [`Rect`] covers the pixels from its
//!   left and top edges up to, not including, its right and bottom edges.
//!   A placement's rectangle is not empty and lies entirely inside its
//!   output; one that does not is rejected, never clipped.
//! - Keys: views and sessions have keys of this crate's own types, which
//!   the outer layer allocates; view keys only grow, as [`ViewKey`]
//!   describes. Outputs are given when the tree is built.
//! - Hit tests and occlusion read only rectangles and the order: the view
//!   that receives a point is the highest one whose rectangle holds it,
//!   and a view is occluded at a point when a higher view's rectangle holds
//!   it.
//!
//! The crate is pure core: `no_std` with `alloc`, without unsafe code,
//! dependencies or interior mutability. It reads no clock, takes no random
//! numbers, uses no floating point and only ordered collections, so the
//! same inputs always give the same outcomes and the same scene. Its
//! collections and the work of each step are bounded by the outputs and
//! the [`Limits`] that the tree is built with, and no input makes it panic.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod geometry;
mod keys;
mod layer;
mod tree;

pub use geometry::{Point, Rect, Size};
pub use keys::{OutputKey, SessionKey, ViewKey};
pub use layer::{Layer, ViewKind};
pub use tree::{ConfigError, Input, Limits, Outcome, Placed, Placement, Rejection, View, ViewTree};
