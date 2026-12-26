//! A formula that is laid out: the boxes of its nodes and what is drawn.

use core::fmt::{self, Write as _};
use core::mem;

use kosmo_math_model::presentation::NodeKind;
use kosmo_math_model::{Fragment, Origin};
use kosmo_types::{Fx, Point, Rect, Size};

use crate::break_lines::{Line, Lines};
use crate::metrics::MathGlyph;
use crate::queries::{Stop, stops_of};
use crate::reuse::Lists;
#[cfg(feature = "call-probes")]
use crate::reuse::MathWork;
use crate::sizes::{MathSizes, bound, fx};
use crate::stretch::PlacedPiece;
use crate::tree::{Area, Cell, Drawn, Reach, Shape};

/// Something to draw of a formula, measured from its top left corner with
/// `y` growing down.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MathDraw {
    /// A glyph.
    Glyph {
        /// The glyph.
        glyph: MathGlyph,
        /// Its size.
        size: Fx,
        /// Its origin, which is on the baseline.
        origin: Point,
        /// Its color.
        ink: Ink,
    },
    /// A filled rectangle, such as a fraction line.
    Rule {
        /// The rectangle.
        rect: Rect,
        /// Its color.
        ink: Ink,
    },
    /// A sign that is assembled from parts, to be filled as one path.
    Assembly {
        /// The parts, from the bottom, each cut where the next one starts.
        pieces: Vec<AssemblyPiece>,
        /// The size of all glyphs.
        size: Fx,
        /// The color.
        ink: Ink,
    },
    /// The frame of an empty place.
    Hole {
        /// The outer edge of the frame.
        rect: Rect,
    },
}

/// A part of a sign in its place. What is drawn of its glyph is between two
/// heights.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AssemblyPiece {
    /// The glyph.
    pub glyph: MathGlyph,
    /// Its origin, which is on its own baseline.
    pub origin: Point,
    /// The height above which nothing of it is drawn.
    pub top: Fx,
    /// The height below which nothing of it is drawn.
    pub bottom: Fx,
}

/// What something is drawn for. Whoever draws it has a color for each.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Ink {
    /// The formula itself.
    Text,
    /// A mark that the formula does not have, such as that an operator is
    /// missing.
    Secondary,
    /// A part that an error is about, and the line below it.
    Error,
}

impl Ink {
    /// The ink of a node of `kind` that no error mark is around.
    fn of(kind: &NodeKind) -> Ink {
        match kind {
            NodeKind::ErrorMark(_) => Ink::Error,
            NodeKind::Hole(_) | NodeKind::Ellipsis(_) | NodeKind::Badge(_) => Ink::Secondary,
            _ => Ink::Text,
        }
    }

    /// The word for it in the text of the boxes.
    fn word(self) -> &'static str {
        match self {
            Ink::Text => "text",
            Ink::Secondary => "secondary",
            Ink::Error => "error",
        }
    }
}

/// A formula that is laid out. Points are measured from its top left corner,
/// with `y` growing down.
///
/// Two of them are equal when they are of equal trees in the same sizes, and
/// everything is in the same place in both and takes up as much room.
pub struct MathBoxes {
    size: Size,
    baseline: Fx,
    pub(crate) sizes: MathSizes,
    pub(crate) lines: Lines,
    pub(crate) boxes: Vec<NodeBox>,
    pub(crate) lists: Lists,
    /// The places for a cursor, in reading order.
    pub(crate) stops: Vec<Stop>,
    draws: Vec<MathDraw>,
    missing: usize,
}

/// What the parts of a formula count in [`MathBoxes::bytes`]: a node, a line,
/// a place for a cursor, something to draw, a part of what a node draws, and
/// where a character starts.
const NODE_BYTES: usize = 320;
const LINE_BYTES: usize = 64;
const STOP_BYTES: usize = 96;
const DRAW_BYTES: usize = 64;
const PART_BYTES: usize = 40;
const LEFT_BYTES: usize = 4;
// A node has the three lengths of its lists beside its box.
const _: () = assert!(mem::size_of::<NodeBox>() + 3 * mem::size_of::<usize>() <= NODE_BYTES);
const _: () = assert!(mem::size_of::<Line>() <= LINE_BYTES);
const _: () = assert!(mem::size_of::<Stop>() <= STOP_BYTES);
const _: () = assert!(mem::size_of::<MathDraw>() <= DRAW_BYTES);
const _: () = assert!(mem::size_of::<AssemblyPiece>() <= PART_BYTES);
const _: () = assert!(mem::size_of::<Drawn>() <= PART_BYTES);
const _: () = assert!(mem::size_of::<PlacedPiece>() <= PART_BYTES);
const _: () = assert!(mem::size_of::<i32>() <= LEFT_BYTES);

/// The box of one node: its cell, and the left end of its baseline.
pub(crate) struct NodeBox {
    pub(crate) cell: Cell,
    pub(crate) x: i32,
    pub(crate) y: i32,
    /// The right end of the node, on its last line.
    pub(crate) right: i32,
    ink: Ink,
    /// The number of the first node on the line that it is on.
    pub(crate) line: usize,
    /// The items that it covers, when it has a source. A list of conditions
    /// covers none: its conditions do, each on its own line.
    pub(crate) items: Option<Fragment>,
}

impl AsRef<Cell> for NodeBox {
    fn as_ref(&self) -> &Cell {
        &self.cell
    }
}

impl MathBoxes {
    /// The nodes `cells` with the shapes and places that they were given in one
    /// line, which draw what is in `lists`, on the lines `lines`.
    pub(crate) fn placed(
        cells: Vec<Cell>,
        lists: Lists,
        sizes: MathSizes,
        lines: Lines,
    ) -> MathBoxes {
        #[cfg(feature = "call-probes")]
        let mut lists = lists;
        #[cfg(feature = "call-probes")]
        {
            lists.work.visited += cells.len();
        }
        let (parts, pieces) = (&lists.parts, &lists.pieces);
        let mut boxes: Vec<NodeBox> = Vec::with_capacity(cells.len());
        // Every line of the formula has room for a cursor of one em, three
        // quarters of it above the baseline, so also a line of a sign alone.
        let (mut above, mut below) = (0, 0);
        for (index, cell) in cells.into_iter().enumerate() {
            let parent = cell.parent.map(|parent| &boxes[parent]);
            let (x, rise) = parent.map_or((0, 0), |parent| {
                (bound(parent.x + cell.left), bound(parent.y + cell.rise))
            });
            let ink = match parent {
                Some(parent) if parent.ink == Ink::Error => Ink::Error,
                _ => Ink::of(cell.node.kind()),
            };
            let own = bound(rise - lines.shift(index).1);
            let size = sizes.at(cell.style.level).units();
            let room = fx(3, size, 4);
            above = above.max(own + room);
            below = below.max(size - room - own);
            // The nodes in one on several lines have the ink of each.
            if let Some(reach) = cell.shape.reach.filter(|_| !lines.part(index, cell.end)) {
                above = above.max(own + reach.top);
                below = below.max(-own - reach.bottom);
            }
            // The line of an error mark is below the box of the mark.
            let (from, to) = cell.shape.parts;
            for part in &parts[from..to] {
                if let Drawn::Rule(area) = part {
                    below = below.max(area.height - area.top - own);
                }
            }
            boxes.push(NodeBox {
                cell,
                x,
                y: rise,
                right: 0,
                ink,
                line: 0,
                items: None,
            });
        }
        // Up to here `x` was the place in one line, and `y` the height above the
        // baseline there.
        let baseline = bound(above);
        for (index, own) in boxes.iter_mut().enumerate() {
            let (right, down) = lines.shift(index);
            let (last, _) = lines.shift(own.cell.end - 1);
            own.right = bound(bound(own.x + own.cell.shape.width) + last);
            own.x = bound(own.x + right);
            own.y = bound(baseline - own.y + down);
        }
        let mut draws = Vec::with_capacity(parts.len());
        let mut missing = 0;
        for own in &boxes {
            let ink = own.ink;
            let size = sizes.at(own.cell.style.level);
            let (from, to) = own.cell.shape.parts;
            for part in &parts[from..to] {
                draws.push(match *part {
                    Drawn::Glyph { glyph, left, rise } => {
                        missing += usize::from(glyph.missing);
                        MathDraw::Glyph {
                            glyph,
                            size,
                            origin: point(bound(own.x + left), bound(own.y - rise)),
                            ink,
                        }
                    }
                    Drawn::Stack {
                        pieces: (from, to),
                        left,
                    } => MathDraw::Assembly {
                        pieces: pieces[from..to]
                            .iter()
                            .map(|piece| own.piece(piece, left))
                            .collect(),
                        size,
                        ink,
                    },
                    Drawn::Rule(area) => MathDraw::Rule {
                        rect: own.rect(area),
                        ink,
                    },
                    Drawn::Hole(area) => MathDraw::Hole {
                        rect: own.rect(area),
                    },
                });
            }
        }
        let stops = stops_of(&mut boxes, &lines, sizes);
        // A cursor after a root or a table can be behind it.
        let whole = || boxes.first().map(|root| root.cell.shape.leaning_width());
        let ends = lines.iter().map(|line| line.end).max();
        let width = ends.or_else(whole).unwrap_or(0);
        let width = stops.iter().fold(width, |width, stop| width.max(stop.x));
        MathBoxes {
            size: size_of(width, bound(baseline + below)),
            baseline: Fx::from_units(baseline),
            sizes,
            lines,
            boxes,
            lists,
            stops,
            draws,
            missing,
        }
    }

    /// The size of the formula. It holds the box of every node, the line below
    /// each marked error, and on each line one em of its size, three quarters
    /// of it above the baseline, so also every cursor. Ink may reach beyond it
    /// to the left and to the right.
    pub fn size(&self) -> Size {
        self.size
    }

    /// How often the formula is broken, 0 when it is in one line and when each
    /// condition of a list is.
    pub fn breaks(&self) -> usize {
        let lines = self.lines.iter();
        lines.filter(|line| line.first != line.formula).count()
    }

    /// How far the baseline of the formula, or of its first line, is below its
    /// top. It is not
    /// rounded: whoever draws the formula puts its baseline on a whole pixel,
    /// up to half a pixel above or below where the box of the formula has it.
    pub fn baseline(&self) -> Fx {
        self.baseline
    }

    /// What to draw, in this order. All glyphs but the parts of an assembled
    /// sign stand on baselines that are whole pixels away from the baseline of
    /// the formula.
    pub fn draws(&self) -> &[MathDraw] {
        &self.draws
    }

    /// The number of glyphs that stand for characters without one.
    pub fn missing_glyphs(&self) -> usize {
        self.missing
    }

    /// The bytes that the formula counts where layouts are kept: a fixed size
    /// for each node, line, sign and place for a cursor, no smaller than what
    /// they take up. The tree does not count. The nodes are shared with whoever
    /// keeps the tree that was laid out; when nobody does, only this keeps them.
    pub fn bytes(&self) -> usize {
        let pieces = self.draws.iter().map(|draw| match draw {
            MathDraw::Assembly { pieces, .. } => pieces.len(),
            _ => 0,
        });
        NODE_BYTES * self.boxes.len()
            + LINE_BYTES * self.lines.iter().count()
            + STOP_BYTES * self.stops.len()
            + DRAW_BYTES * self.draws.len()
            + PART_BYTES * (pieces.sum::<usize>() + self.lists.parts.len())
            + PART_BYTES * self.lists.pieces.len()
            + LEFT_BYTES * self.lists.lefts.len()
    }

    /// What it took to lay the formula out. This exists only with the feature
    /// `call-probes`, which only the command line turns on. Equal boxes can
    /// have different numbers.
    #[cfg(feature = "call-probes")]
    pub fn work(&self) -> MathWork {
        self.lists.work
    }

    /// The formula as text. Every number is an integer; lengths are in 1/64
    /// pixel. Equal layouts have the same text, but not all with the same text
    /// are equal: it does not say, for instance, where the characters of a node
    /// start.
    ///
    /// The first line is `math-boxes 1`, the format and its version, and the
    /// second line has the size and the baseline. When the formula is broken, a
    /// line follows for each of its lines, with the number of its first node,
    /// that of the node that is broken, how far it is moved to the right and
    /// down, and where it ends. A node on several lines has the place where it
    /// starts, and the width and the ink that it has in one. A line follows for
    /// each node, in reading order from the root: its number, that of its parent,
    /// its kind, its origin, its script level and style, the left end of its
    /// baseline, its width and how far its ink reaches above and below the
    /// baseline. An origin is `-`, `template 7` or `items 0 2 5`, a block
    /// and a range. The last lines are what is drawn: a glyph by its font
    /// and its number, with an `!` when it stands for a missing one, a rule
    /// and the frame of a hole by their corner and size, and an assembled sign
    /// by its size and a line for each part, with the two heights between
    /// which it is drawn. A glyph, a rule and an assembled sign end with the
    /// word for their color, `text`, `secondary` or `error`.
    pub fn text(&self) -> String {
        let mut text = String::from("math-boxes 1\n");
        // Writing to a string does not fail.
        let _ = self.write(&mut text);
        text
    }

    fn write(&self, text: &mut String) -> fmt::Result {
        let (width, height) = (self.size.width().units(), self.size.height().units());
        let baseline = self.baseline.units();
        writeln!(text, "size {width} {height} baseline {baseline}")?;
        for line in self.lines.iter() {
            let Line {
                first,
                formula,
                right,
                down,
                end,
            } = line;
            writeln!(
                text,
                "line {first} of {formula} moved {right} {down} end {end}"
            )?;
        }
        for (index, NodeBox { cell, x, y, .. }) in self.boxes.iter().enumerate() {
            write!(text, "{index} parent ")?;
            match cell.parent {
                Some(parent) => write!(text, "{parent}")?,
                None => write!(text, "-")?,
            }
            write!(text, " kind {} origin ", cell.node.kind().name())?;
            match cell.node.origin() {
                Origin::Template(id) => write!(text, "template {}", id.get())?,
                Origin::Fragment(items) => {
                    let block = items.block().get();
                    write!(text, "items {block} {} {}", items.start(), items.end())?;
                }
                Origin::Frame => write!(text, "-")?,
            }
            let style = match (cell.style.compact, cell.style.cramped) {
                (false, false) => "display",
                (false, true) => "display cramped",
                (true, false) => "compact",
                (true, true) => "compact cramped",
            };
            let (up, down) = cell
                .shape
                .reach
                .map_or((0, 0), |reach| (reach.top, -reach.bottom));
            writeln!(
                text,
                " level {} {style} at {x} {y} width {} ink {up} {down}",
                cell.style.level, cell.shape.width
            )?;
        }
        for draw in &self.draws {
            match draw {
                MathDraw::Glyph {
                    glyph,
                    size,
                    origin,
                    ink,
                } => {
                    let mark = if glyph.missing { "!" } else { "" };
                    let (x, y) = (origin.x.units(), origin.y.units());
                    writeln!(
                        text,
                        "glyph {}:{}{mark} size {} at {x} {y} {}",
                        glyph.font,
                        glyph.id,
                        size.units(),
                        ink.word()
                    )?;
                }
                MathDraw::Rule { rect, ink } => {
                    writeln!(text, "rule {} {}", Corners(*rect), ink.word())?;
                }
                MathDraw::Assembly { pieces, size, ink } => {
                    writeln!(text, "assembly size {} {}", size.units(), ink.word())?;
                    for piece in pieces {
                        writeln!(
                            text,
                            "piece {}:{} at {} {} from {} to {}",
                            piece.glyph.font,
                            piece.glyph.id,
                            piece.origin.x.units(),
                            piece.origin.y.units(),
                            piece.top.units(),
                            piece.bottom.units()
                        )?;
                    }
                }
                MathDraw::Hole { rect } => writeln!(text, "hole {}", Corners(*rect))?,
            }
        }
        Ok(())
    }
}

impl MathBoxes {
    /// Where the characters of the node `own` start, if it is a token.
    pub(crate) fn lefts_of(&self, own: &NodeBox) -> &[i32] {
        let (from, to) = own.cell.shape.lefts;
        &self.lists.lefts[from..to]
    }

    /// Where the node `own` and its characters are, and what it takes up.
    fn place_of(&self, own: &NodeBox) -> (Point, i32, Option<Reach>, &[i32]) {
        let Shape { width, reach, .. } = own.cell.shape;
        (point(own.x, own.y), width, reach, self.lefts_of(own))
    }
}

impl PartialEq for MathBoxes {
    fn eq(&self, other: &MathBoxes) -> bool {
        let root = |boxes: &MathBoxes| boxes.boxes.first().map(|own| own.cell.node.clone());
        let places = self.boxes.iter().map(|own| self.place_of(own));
        // The other parts of the boxes, such as the baseline and the places for
        // a cursor, follow from these. The size does not: how far the last
        // glyph leans is only in the width of the formula.
        self.sizes == other.sizes
            && self.size == other.size
            && self.lines == other.lines
            && root(self) == root(other)
            && places.eq(other.boxes.iter().map(|own| other.place_of(own)))
            && self.draws == other.draws
    }
}

impl Eq for MathBoxes {}

/// The text of the boxes, since the node of each box would write all nodes
/// below it.
impl fmt::Debug for MathBoxes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text())
    }
}

/// A rectangle in the text of the boxes.
struct Corners(Rect);

impl fmt::Display for Corners {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (origin, size) = (self.0.origin(), self.0.size());
        write!(
            f,
            "at {} {} size {} {}",
            origin.x.units(),
            origin.y.units(),
            size.width().units(),
            size.height().units()
        )
    }
}

impl NodeBox {
    /// `area` of the node, measured like the boxes.
    fn rect(&self, area: Area) -> Rect {
        Rect::new(
            point(bound(self.x + area.left), bound(self.y - area.top)),
            size_of(area.width, area.height),
        )
    }
}

impl NodeBox {
    /// `piece` of a sign of the node, `left` from its left end, measured like
    /// the boxes.
    fn piece(&self, piece: &PlacedPiece, left: i32) -> AssemblyPiece {
        let height = |rise: i32| Fx::from_units(bound(self.y - rise));
        AssemblyPiece {
            glyph: piece.glyph,
            origin: Point::new(Fx::from_units(bound(self.x + left)), height(piece.rise)),
            top: height(piece.top),
            bottom: height(piece.bottom),
        }
    }
}

pub(crate) fn point(x: i32, y: i32) -> Point {
    Point::new(Fx::from_units(x), Fx::from_units(y))
}

/// The size `width` by `height`, neither of them below 0.
pub(crate) fn size_of(width: i32, height: i32) -> Size {
    let side = |length: i32| Fx::from_units(length.max(0));
    // Neither side is negative, so there is a size.
    Size::new(side(width), side(height)).unwrap_or(Size::ZERO)
}
