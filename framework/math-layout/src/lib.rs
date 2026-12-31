//! The typesetting of formulas: where each glyph, line and frame of a
//! formula in two dimensions goes.
//!
//! [`layout`] sets a [`PresentationTree`] in the three sizes of a
//! [`MathSizes`]. It reads the tree and the [`MathMetrics`] of a math font
//! and nothing else: it knows neither fonts nor the formula behind the tree,
//! and whoever draws the result draws what [`MathBoxes::draws`] lists. The
//! rules are those of the section Math typesetting in
//! `docs/architecture.md`, and the unit tests are named after them.
//!
//! All lengths are in 26.6 fixed point, computed in integers, so the result
//! is the same on every machine. A length in design units is converted once,
//! to the nearest 1/64 pixel. The baselines of scripts, numerators and
//! denominators are whole pixels away from the baseline of the formula, so
//! all of them are on whole pixels when that one is.
//!
//! Brackets, bars and radical signs grow with what they enclose: with a
//! taller glyph of the font or, when it has none that is high enough,
//! assembled from parts.
//!
//! A node of a kind that this crate does not know is drawn as the line of text
//! that [`Node::linear_text`] writes.
//!
//! [`layout`] sets a formula in one line. [`fit`] sets the formulas of a result
//! in a width: it breaks those that are too wide into lines, and sets all of
//! them smaller when that is not enough.
//!
//! After a change of the formula, [`layout`] takes the boxes from before the
//! change as well and lays out only what it does not find there in its place.
//! With the feature `call-probes`, off by default and turned on only from the
//! command line, `MathBoxes::work` and `Fitted::laid_out` report how many nodes
//! were laid out; ordinary builds compile no count.
//!
//! ```
//! use kosmo_math_layout::{
//!     Corner, MathConstant, MathDraw, MathGlyph, MathMetrics, MathSizes, Part, Variant, layout,
//! };
//! use kosmo_math_model::presentation::{Node, NodeKind, PresentationTree};
//! use kosmo_math_model::Origin;
//! use kosmo_types::{Fx, Point, Rect, Size};
//!
//! /// Every glyph is a square of half an em on the baseline.
//! struct Squares;
//!
//! impl MathMetrics for Squares {
//!     fn units_per_em(&self, _font: u8) -> u16 {
//!         1000
//!     }
//!     fn constant(&self, constant: MathConstant) -> i32 {
//!         match constant {
//!             MathConstant::ScriptPercentScaleDown => 70,
//!             MathConstant::ScriptScriptPercentScaleDown => 50,
//!             // To be short. A real font names every constant, so that a
//!             // new one does not get a value by accident.
//!             _ => 100,
//!         }
//!     }
//!     fn x_height(&self) -> i32 {
//!         400
//!     }
//!     fn glyph(&self, c: char, _level: u8) -> MathGlyph {
//!         MathGlyph { font: 0, id: c as u16, missing: false }
//!     }
//!     fn advance(&self, _glyph: MathGlyph) -> i32 {
//!         500
//!     }
//!     fn italics_correction(&self, _glyph: MathGlyph) -> i32 {
//!         0
//!     }
//!     fn kern(&self, _glyph: MathGlyph, _corner: Corner, _height: i32) -> i32 {
//!         0
//!     }
//!     // No sign grows.
//!     fn variants(&self, _glyph: MathGlyph, out: &mut Vec<Variant>) {
//!         out.clear();
//!     }
//!     fn assembly(&self, _glyph: MathGlyph, out: &mut Vec<Part>) {
//!         out.clear();
//!     }
//!     fn min_connector_overlap(&self) -> i32 {
//!         0
//!     }
//!     fn ink(&mut self, _glyph: MathGlyph, size: Fx) -> Rect {
//!         let side = Fx::from_units(size.units() / 2);
//!         let top = Fx::from_units(-side.units());
//!         Rect::new(Point::new(Fx::ZERO, top), Size::new(side, side).unwrap_or_default())
//!     }
//! }
//!
//! // `12` at 16 pixels: two digits, half an em apart, 12 pixels below the
//! // top, since a line has three quarters of an em above its baseline.
//! let number = Node::new(NodeKind::Number("12".into()), Origin::Frame)?;
//! let sizes = MathSizes::scaled(Fx::from_units(1024), &Squares);
//! let boxes = layout(&PresentationTree::new(number), sizes, &mut Squares, None)?;
//! assert_eq!(boxes.size().width(), Fx::from_units(1024));
//! assert_eq!(boxes.baseline(), Fx::from_units(768));
//! let places: Vec<Point> = boxes
//!     .draws()
//!     .iter()
//!     .filter_map(|draw| match draw {
//!         MathDraw::Glyph { origin, .. } => Some(*origin),
//!         _ => None,
//!     })
//!     .collect();
//! let at = |x| Point::new(Fx::from_units(x), Fx::from_units(768));
//! assert_eq!(places, [at(0), at(512)]);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! [`Node::linear_text`]: kosmo_math_model::presentation::Node::linear_text
//! [`PresentationTree`]: kosmo_math_model::presentation::PresentationTree

#![forbid(unsafe_code)]
#![deny(clippy::float_arithmetic)]

extern crate alloc;

// The tests include files that name the crate as its users do.
#[cfg(test)]
extern crate self as kosmo_math_layout;

mod boxes;
mod break_lines;
mod fraction;
mod marks;
mod metrics;
mod queries;
mod radicals;
mod reuse;
mod row;
mod scripts;
mod sizes;
mod stretch;
mod style;
mod table;
mod tokens;
mod tree;

#[cfg(test)]
mod tests;

pub use boxes::{AssemblyPiece, Ink, MathBoxes, MathDraw};
pub use break_lines::{Fitted, fit};
pub use metrics::{Corner, MathConstant, MathGlyph, MathMetrics, Part, Variant};
#[cfg(feature = "call-probes")]
pub use reuse::MathWork;
pub use sizes::MathSizes;
pub use tree::{MAX_DEPTH, MAX_GLYPHS, MAX_NODES, TooLarge, layout};
