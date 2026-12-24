//! Signs that grow: which glyph is high enough, and how one is assembled
//! from parts when none is.

use kosmo_math_model::presentation::Operator;

use crate::metrics::{MathConstant, MathGlyph, Part};
use crate::sizes::{bound, fx, half_in_pixels};
use crate::tree::{Drawn, Edge, Engine, Reach, Shape, TooLarge};

/// The most parts of one sign.
pub(crate) const MAX_PARTS: usize = 1024;

/// What a sign is drawn with, and the reach of its ink above and below its
/// own baseline.
pub(crate) enum Tall {
    /// Its own glyph or, when it is `taller`, one of its variants.
    Glyph {
        glyph: MathGlyph,
        reach: Reach,
        taller: bool,
    },
    /// Its parts, which stand on the baseline.
    Stack { stack: Stack, reach: Reach },
}

impl Tall {
    pub(crate) fn reach(&self) -> Reach {
        match self {
            Tall::Glyph { reach, .. } | Tall::Stack { reach, .. } => *reach,
        }
    }
}

/// Parts of a sign one above the other, in design units.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Stack {
    /// The parts that are used, from the bottom.
    pub(crate) pieces: Vec<Piece>,
    pub(crate) height: i64,
    /// Whether it is lower than was asked for, since it has all the parts
    /// that one sign may have.
    pub(crate) short: bool,
}

/// A part in its place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Piece {
    pub(crate) glyph: MathGlyph,
    /// The bottom of its ink above the bottom of the stack.
    pub(crate) bottom: i64,
    /// How far it overlaps the piece below it, 0 for the lowest.
    pub(crate) overlap: i64,
}

/// The most that `upper` may overlap `lower`, the part below it.
fn connector(lower: &Part, upper: &Part) -> i64 {
    let straight = lower.end.min(upper.start);
    straight.min(lower.advance).min(upper.advance).into()
}

/// Stacks `parts` to the height `target`: with as few extenders as reach it
/// at the overlap `least`, and then with the largest overlap that still does.
/// The extenders are all repeated as often as each other, and there are at most
/// `limit` parts in all. `None` when the parts have no extender, or do not grow
/// with one more of each.
pub(crate) fn stack(parts: &[Part], least: i64, target: i64, limit: usize) -> Option<Stack> {
    if parts.iter().any(|part| part.advance <= 0) {
        return None;
    }
    let extenders = parts.iter().filter(|part| part.extender).count();
    let others = parts.len() - extenders;
    let most = limit.checked_sub(others)?.checked_div(extenders)?;
    let growth: i64 = parts
        .iter()
        .filter(|part| part.extender)
        .map(|part| i64::from(part.advance) - least.min(connector(part, part)))
        .sum();
    if most == 0 || growth <= 0 {
        return None;
    }
    // The height with each extender once, and without them.
    let once = pile(parts, 1, least).height;
    let times = if others > 0 && target <= pile(parts, 0, least).height {
        0
    } else if target <= once {
        1
    } else {
        let more = (target - once + growth - 1) / growth;
        usize::try_from(more).map_or(most, |more| more.saturating_add(1).min(most))
    };
    let count = others + times * extenders;
    let advances: i64 = sequence(parts, times)
        .map(|part| i64::from(part.advance))
        .sum();
    // One piece alone has no joint.
    let joints = i64::try_from(count).map_or(1, |count| (count - 1).max(1));
    let overlap = least.max((advances - target).div_euclid(joints));
    let mut stack = pile(parts, times, overlap);
    stack.short = stack.height < target;
    Some(stack)
}

/// `parts` with every extender `times` times in its place.
fn sequence(parts: &[Part], times: usize) -> impl Iterator<Item = &Part> {
    parts.iter().flat_map(move |part| {
        let times = if part.extender { times } else { 1 };
        core::iter::repeat_n(part, times)
    })
}

/// The stack of `parts` with every extender `times` times, in which each
/// piece overlaps the one below it by `overlap` or as much as it can.
fn pile(parts: &[Part], times: usize, overlap: i64) -> Stack {
    let mut pieces = Vec::new();
    let mut height = 0;
    let mut below: Option<&Part> = None;
    for part in sequence(parts, times) {
        let overlap = below.map_or(0, |below| overlap.min(connector(below, part)));
        let bottom = height - overlap;
        pieces.push(Piece {
            glyph: part.glyph,
            bottom,
            overlap,
        });
        height = bottom + i64::from(part.advance);
        below = Some(part);
    }
    Stack {
        pieces,
        height,
        short: false,
    }
}

impl Engine<'_> {
    /// The sign `sign`, which is the node `index`, around `content`: a
    /// bracket, a brace or a bar. It is centered on the axis.
    pub(crate) fn grown(
        &mut self,
        index: usize,
        sign: Operator,
        content: Option<Reach>,
    ) -> Result<Shape, TooLarge> {
        // Each of them is drawn as one character.
        let Some(c) = sign.drawn().chars().next() else {
            return Ok(Shape::default());
        };
        let size = self.size(index);
        let units = self.units(0);
        let axis = self.constant(MathConstant::AxisHeight, size);
        let Reach { top, bottom } = content.unwrap_or(Reach { top: 0, bottom: 0 });
        // As far around the axis as the content, in design units rounded up,
        // and then a tenth or half an em less, whichever is higher.
        let half = (top - axis).max(axis - bottom);
        let whole = -(-2 * i64::from(half) * units).div_euclid(size.into());
        let need = (-(-901 * whole).div_euclid(1000)).max(whole - units / 2);
        let tall = self.tall(c, size, need);
        let Reach { top, bottom } = tall.reach();
        let rise = half_in_pixels(2 * axis - top - bottom);
        self.draw_tall(&tall, size, 0, rise)
    }

    /// The sign `c` at the size `size`, at least `need` high in design units
    /// of the math font where the font has it so high. The script level does
    /// not matter: these signs have no other glyphs there.
    pub(crate) fn tall(&mut self, c: char, size: i32, need: i64) -> Tall {
        let units = self.units(0);
        let own = self.glyph(c, 0);
        let reach = self.edges(own, size);
        // Whether the sign itself is at least `height` design units high.
        let is_own = |height: i64| {
            i64::from(reach.top - reach.bottom) * units >= height.saturating_mul(size.into())
        };
        if is_own(need) {
            return Tall::Glyph {
                glyph: own,
                reach,
                taller: false,
            };
        }
        let mut variants = Vec::new();
        self.metrics.variants(own, &mut variants);
        let variant = variants
            .iter()
            .find(|variant| i64::from(variant.advance) >= need);
        if let Some(variant) = variant {
            return self.variant(own, variant.glyph, size);
        }
        let largest = variants.last().copied();
        let mut parts = Vec::new();
        self.metrics.assembly(own, &mut parts);
        let least = self.metrics.min_connector_overlap().into();
        let stack = stack(&parts, least, need, MAX_PARTS);
        // Parts that do not reach the height must at least be higher than the
        // largest glyph.
        let stack = stack.filter(|stack| {
            let is_lower = largest.map_or_else(
                || is_own(stack.height),
                |largest| stack.height <= largest.advance.into(),
            );
            !stack.short || !is_lower
        });
        match (stack, largest) {
            (Some(stack), _) => {
                let reach = Reach {
                    top: fx(stack.height, size, units),
                    bottom: 0,
                };
                Tall::Stack { stack, reach }
            }
            (None, Some(largest)) => self.variant(own, largest.glyph, size),
            (None, None) => Tall::Glyph {
                glyph: own,
                reach,
                taller: false,
            },
        }
    }

    /// The glyph `glyph` for the sign `own`, which can be the first of its own
    /// variants.
    fn variant(&mut self, own: MathGlyph, glyph: MathGlyph, size: i32) -> Tall {
        Tall::Glyph {
            glyph,
            reach: self.edges(glyph, size),
            taller: glyph != own,
        }
    }

    /// The reach of the ink of `glyph`, both ends on the baseline when it
    /// draws nothing.
    fn edges(&mut self, glyph: MathGlyph, size: i32) -> Reach {
        self.reach(glyph, size)
            .unwrap_or(Reach { top: 0, bottom: 0 })
    }

    /// Draws `tall` for the node that is being measured, `left` from its left
    /// end and with its baseline `rise` above that of the node, and gives the
    /// shape of the sign alone.
    pub(crate) fn draw_tall(
        &mut self,
        tall: &Tall,
        size: i32,
        left: i32,
        rise: i32,
    ) -> Result<Shape, TooLarge> {
        let units = self.units(0);
        let reach = Some(tall.reach().raised(rise));
        match tall {
            Tall::Glyph { glyph, taller, .. } => {
                let glyph = *glyph;
                self.draw(Drawn::Glyph { glyph, left, rise })?;
                let units = self.units(glyph.font);
                let advance = self.metrics.advance(glyph).into();
                let italic = self.metrics.italics_correction(glyph).into();
                let edge = Some(Edge { glyph, size, rise });
                Ok(Shape {
                    width: fx(advance, size, units).max(0),
                    italic: fx(italic, size, units),
                    reach,
                    first: edge,
                    last: edge,
                    boxed: *taller,
                    ..Shape::default()
                })
            }
            Tall::Stack { stack, .. } => {
                let from = self.lists.pieces.len();
                let mut width = 0;
                for (index, piece) in stack.pieces.iter().enumerate() {
                    let glyph = piece.glyph;
                    let ink = self.edges(glyph, size);
                    let baseline = bound(fx(piece.bottom, size, units) - ink.bottom);
                    // Two pieces are cut at the middle of their overlap, the
                    // ends of the whole sign nowhere.
                    let cut = |joint: &Piece| fx(2 * joint.bottom + joint.overlap, size, 2 * units);
                    let top = stack
                        .pieces
                        .get(index + 1)
                        .map_or(bound(baseline + ink.top), cut);
                    let bottom = if index == 0 {
                        bound(baseline + ink.bottom)
                    } else {
                        cut(piece)
                    };
                    self.lists.pieces.push(PlacedPiece {
                        glyph,
                        rise: bound(rise + baseline),
                        top: bound(rise + top),
                        bottom: bound(rise + bottom),
                    });
                    let advance = self.metrics.advance(glyph).into();
                    width = fx(advance, size, self.units(glyph.font)).max(width);
                }
                let pieces = (from, self.lists.pieces.len());
                self.draw(Drawn::Stack { pieces, left })?;
                Ok(Shape {
                    width,
                    reach,
                    boxed: true,
                    ..Shape::default()
                })
            }
        }
    }
}

/// A piece of a sign that a node draws, with its heights above the baseline
/// of the node.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PlacedPiece {
    pub(crate) glyph: MathGlyph,
    /// Its baseline.
    pub(crate) rise: i32,
    /// Where it is cut above and below.
    pub(crate) top: i32,
    pub(crate) bottom: i32,
}
