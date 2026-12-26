//! The way from a tree to its boxes: the nodes in a list, the shape of each
//! from the shapes below it, and then their places.
//!
//! Nothing here calls itself for a node inside a node. The nodes of a tree
//! are in a list in reading order, each before the nodes below it, so going
//! through the list from its end meets the parts of a node before the node.

use core::fmt;

use kosmo_math_model::presentation::{Form, Node, NodeKind, Operator, PresentationTree, Symbol};
use kosmo_math_model::{HoleKind, Origin};
use kosmo_types::Fx;

use crate::boxes::MathBoxes;
use crate::break_lines::Lines;
use crate::metrics::{Corner, MathConstant, MathGlyph, MathMetrics};
use crate::reuse::Lists;
use crate::sizes::{MOST, MathSizes, bound, fx};
use crate::style::{Style, nested};

/// The most nodes that a tree may have to be laid out.
pub const MAX_NODES: usize = 8192;

/// The most glyphs that a formula may be drawn with, the parts of assembled
/// signs among them: as many as a display list has room for.
pub const MAX_GLYPHS: usize = 65_536;

/// The deepest that fractions, roots, scripts, piecewise values, brackets and
/// the operands of signs may nest in a tree that is laid out.
pub const MAX_DEPTH: usize = 64;

/// Why a tree is not laid out. It is shown as a line of text instead.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TooLarge {
    /// The tree has more than [`MAX_NODES`] nodes.
    Nodes,
    /// The formula needs more than [`MAX_GLYPHS`] glyphs.
    Glyphs,
    /// The tree nests deeper than [`MAX_DEPTH`].
    Depth,
    /// The formula has to be broken into lines, and reaches 2^18 pixels in one
    /// line, or down in several. Only [`fit`](crate::fit()) answers this.
    Size,
}

impl fmt::Display for TooLarge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TooLarge::Nodes => write!(f, "the formula has more than {MAX_NODES} nodes"),
            TooLarge::Glyphs => write!(f, "the formula has more than {MAX_GLYPHS} glyphs"),
            TooLarge::Depth => write!(f, "the formula nests deeper than {MAX_DEPTH} levels"),
            TooLarge::Size => write!(f, "the formula reaches 2^18 pixels"),
        }
    }
}

impl core::error::Error for TooLarge {}

/// Sets the formula `tree` in `sizes` with a font of the metrics `metrics`.
///
/// A tree with more than [`MAX_NODES`] nodes, with more than [`MAX_GLYPHS`]
/// glyphs or deeper than [`MAX_DEPTH`] is not laid out. In the depth of a
/// node, each fraction, root, superscript and subscript around it counts one,
/// but a script does not count for its base. So does each piecewise table and
/// each pair of brackets or bars around it, but for brackets without a source,
/// and each prefix sign − or ¬ whose operand it belongs to. The operand ends
/// where the editing structure ends it, or before that where a left bracket has
/// no partner, so what that structure may nest is not too deep here.
///
/// `previous` is an earlier layout with the same metrics, such as the one
/// before a change of the formula. The boxes are the same with it and without
/// it, but what is in the same place in both trees is not laid out again when
/// the sizes are the same too. In a row of another length it is looked for from
/// both ends, as far as the rows are the same. Origins do not matter for that.
/// An earlier layout of another formula does no harm; after a change of the font
/// there must be none.
pub fn layout(
    tree: &PresentationTree,
    sizes: MathSizes,
    metrics: &mut dyn MathMetrics,
    previous: Option<&MathBoxes>,
) -> Result<MathBoxes, TooLarge> {
    let mut cells = cells_of(tree)?;
    link_rows(&mut cells);
    check_depth(&cells)?;
    let mut engine = Engine::new(metrics, sizes, cells);
    engine.measure(previous.filter(|previous| previous.sizes == sizes))?;
    let lines = Lines::default();
    Ok(MathBoxes::placed(engine.cells, engine.lists, sizes, lines))
}

/// A node in its place in the list.
pub(crate) struct Cell {
    pub(crate) node: Node,
    /// The node that it is a child of, none for the root.
    pub(crate) parent: Option<usize>,
    /// The place in the list after the last node below this one.
    pub(crate) end: usize,
    pub(crate) style: Style,
    /// Whether it stands in a row, by itself or in an error mark that does.
    pub(crate) in_a_row: bool,
    /// Whether it is a row that is a pair of brackets or bars or a piecewise
    /// value, which is one item of a row around it.
    pub(crate) unit: bool,
    /// Whether it is [open](Cell::is_open), holds nodes and stands in a row.
    /// Its nodes stand in the outer row as if they were in its place.
    pub(crate) loose: bool,
    pub(crate) shape: Shape,
    /// How far its left end is from that of its parent.
    pub(crate) left: i32,
    /// How far its baseline is above that of its parent.
    pub(crate) rise: i32,
}

impl Cell {
    /// Whether it is an error mark or a row that is not a unit, so that what is
    /// in it could stand in a row around it too.
    pub(crate) fn is_open(&self) -> bool {
        is_mark(self) || is_row(self) && !self.unit
    }
}

impl AsRef<Cell> for Cell {
    fn as_ref(&self) -> &Cell {
        self
    }
}

/// What a node takes up and what the nodes around it need to know of it, in
/// 1/64 pixel from the left end of its baseline.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Shape {
    pub(crate) width: i32,
    /// How far its last glyph leans beyond the width. Whatever follows
    /// stands that much farther to the right.
    pub(crate) italic: i32,
    /// How far its ink reaches up and down, none without ink.
    pub(crate) reach: Option<Reach>,
    /// Its first glyph, when a glyph is what stands at its left end.
    pub(crate) first: Option<Edge>,
    /// Its last glyph, when a glyph is what stands at its right end.
    pub(crate) last: Option<Edge>,
    /// Whether nothing of it is drawn and it has no width: typed spaces, a
    /// sign that is not drawn, and a row of these.
    pub(crate) blank: bool,
    /// Whether it ends in a box and not in a glyph of the line, which a
    /// script moves farther away from the baseline for.
    pub(crate) boxed: bool,
    /// Whether it is a name of two or more letters, or has one as its base.
    pub(crate) name: bool,
    /// What it draws itself, from and to a place in the list of parts.
    pub(crate) parts: (usize, usize),
    /// Where its characters start, from and to a place in the list of these.
    pub(crate) lefts: (usize, usize),
}

/// How far ink reaches above the baseline, with both heights measured
/// upwards.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Reach {
    pub(crate) top: i32,
    pub(crate) bottom: i32,
}

impl Shape {
    /// The width with the lean of the last glyph, in which the node ends for
    /// what is not in a row with it. A glyph that leans back takes nothing.
    pub(crate) fn leaning_width(&self) -> i32 {
        bound(self.width + self.italic.max(0))
    }
}

impl Reach {
    /// The reach of ink moved up by `rise`.
    pub(crate) fn raised(self, rise: i32) -> Reach {
        Reach {
            top: bound(self.top + rise),
            bottom: bound(self.bottom + rise),
        }
    }

    /// The reach of the ink of both.
    pub(crate) fn joined(one: Option<Reach>, other: Option<Reach>) -> Option<Reach> {
        match (one, other) {
            (Some(one), Some(other)) => Some(Reach {
                top: one.top.max(other.top),
                bottom: one.bottom.min(other.bottom),
            }),
            (one, other) => one.or(other),
        }
    }
}

/// A glyph at the left or right end of a node, where a script meets it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Edge {
    pub(crate) glyph: MathGlyph,
    pub(crate) size: i32,
    /// How far its baseline is above that of the node.
    pub(crate) rise: i32,
}

/// Something that a node draws itself, with its left end and its height
/// above the baseline measured from those of the node.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Drawn {
    Glyph {
        glyph: MathGlyph,
        left: i32,
        rise: i32,
    },
    /// A sign made of the pieces from and to a place in the list of pieces.
    Stack {
        pieces: (usize, usize),
        left: i32,
    },
    Rule(Area),
    Hole(Area),
}

/// A rectangle whose top is `top` above the baseline.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Area {
    pub(crate) left: i32,
    pub(crate) top: i32,
    pub(crate) width: i32,
    pub(crate) height: i32,
}

/// Whether the engine sets nodes of `kind`. Any other node is drawn as a
/// line of text and has no nodes below it in the list.
fn is_set(kind: &NodeKind) -> bool {
    matches!(
        kind,
        NodeKind::Number(_)
            | NodeKind::Identifier(_)
            | NodeKind::Operator(_)
            | NodeKind::Text(_)
            | NodeKind::Row(_)
            | NodeKind::Fraction { .. }
            | NodeKind::SquareRoot(_)
            | NodeKind::NthRoot { .. }
            | NodeKind::Superscript { .. }
            | NodeKind::Subscript { .. }
            | NodeKind::SubSuperscript { .. }
            | NodeKind::Table(_)
            | NodeKind::Hole(_)
            | NodeKind::Ellipsis(_)
            | NodeKind::ConditionList(_)
            | NodeKind::Badge(_)
            | NodeKind::ErrorMark(_)
    )
}

/// The nodes of `tree` in reading order, each with its style.
fn cells_of(tree: &PresentationTree) -> Result<Vec<Cell>, TooLarge> {
    if tree.root().count() > MAX_NODES {
        return Err(TooLarge::Nodes);
    }
    let mut cells: Vec<Cell> = Vec::with_capacity(tree.root().count());
    // The nodes that are still to be listed, the next one at the end.
    let mut waiting = vec![(tree.root(), None, Style::FORMULA)];
    while let Some((node, parent, style)) = waiting.pop() {
        let index = cells.len();
        if is_set(node.kind()) {
            let first = waiting.len();
            let children = node.children().enumerate();
            waiting.extend(
                children
                    .map(|(slot, child)| (child, Some(index), style.of_child(node.kind(), slot))),
            );
            waiting[first..].reverse();
        }
        let in_a_row = parent.is_some_and(|parent| {
            let around = &cells[parent];
            is_row(around) || is_mark(around) && around.in_a_row
        });
        cells.push(Cell {
            node: node.clone(),
            parent,
            end: index + 1,
            style,
            in_a_row,
            unit: false,
            loose: false,
            shape: Shape::default(),
            left: 0,
            rise: 0,
        });
    }
    Ok(cells)
}

/// Finds where the nodes below each node end, and which nodes are units and
/// which are loose.
fn link_rows(cells: &mut [Cell]) {
    for index in (0..cells.len()).rev() {
        cells[index].unit = is_row(&cells[index]) && is_unit(cells, index);
        let own = &cells[index];
        cells[index].loose = own.in_a_row && own.end > index + 1 && own.is_open();
        if let Some(parent) = cells[index].parent {
            cells[parent].end = cells[parent].end.max(cells[index].end);
        }
    }
}

fn is_row(cell: &Cell) -> bool {
    matches!(cell.node.kind(), NodeKind::Row(_))
}

pub(crate) fn is_mark(cell: &Cell) -> bool {
    matches!(cell.node.kind(), NodeKind::ErrorMark(_))
}

/// Whether the row `index` is a pair of brackets or bars or a piecewise value,
/// which are one item of a row around them.
fn is_unit(cells: &[Cell], index: usize) -> bool {
    let end = cells[index].end;
    let next = |from| item_from(cells, from, end);
    let Some(first) = next(index + 1) else {
        return false;
    };
    if growing(&cells[first]).is_none_or(|sign| sign.form() != Form::Prefix) {
        return false;
    }
    if table_after(cells, first, end).is_some() {
        return true;
    }
    let mut last = first;
    let mut item = next(cells[first].end);
    while let Some(index) = item {
        last = index;
        item = next(cells[index].end);
    }
    growing(&cells[last]).is_some_and(|sign| sign.form() == Form::Postfix)
}

/// The table that follows the item `brace` of a row that ends before `end`,
/// when it is the brace of a piecewise value.
pub(crate) fn table_after(cells: &[Cell], brace: usize, end: usize) -> Option<usize> {
    if !opens_table(&cells[brace]) {
        return None;
    }
    let next = item_from(cells, cells[brace].end, end)?;
    matches!(cells[next].node.kind(), NodeKind::Table(_)).then_some(next)
}

/// Whether `cell` is a brace that grows.
pub(crate) fn opens_table(cell: &Cell) -> bool {
    growing(cell).is_some_and(|sign| sign.symbol() == Symbol::LeftBrace)
}

/// The sign of a node that grows with what stands beside it in its row.
pub(crate) fn growing(cell: &Cell) -> Option<&Operator> {
    match cell.node.kind() {
        NodeKind::Operator(sign) if sign.is_stretchy() => Some(sign),
        _ => None,
    }
}

/// The first node of the list from `from` on, but before `end`, that stands
/// in a row by itself. A loose node gives way to its nodes, which follow it.
pub(crate) fn item_from<C: AsRef<Cell>>(cells: &[C], from: usize, end: usize) -> Option<usize> {
    (from..end).find(|index| !cells[*index].as_ref().loose)
}

/// Fails when a node is deeper than [`MAX_DEPTH`].
fn check_depth(cells: &[Cell]) -> Result<(), TooLarge> {
    let mut depths = vec![0_usize; cells.len()];
    // The table of a piecewise value, the last one that was met.
    let mut piecewise = None;
    for (index, cell) in cells.iter().enumerate() {
        let depth = depths[index];
        if depth > MAX_DEPTH {
            return Err(TooLarge::Depth);
        }
        if cell.loose {
            continue;
        }
        let kind = cell.node.kind();
        if !is_row(cell) {
            let cells_nest = usize::from(piecewise == Some(index));
            let mut child = index + 1;
            let mut slot = 0;
            while child < cell.end {
                depths[child] = depth + nested(kind, slot) + cells_nest;
                child = cells[child].end;
                slot += 1;
            }
            continue;
        }
        // The signs whose operand comes next. It ends at a sign between two
        // operands and where one is missing, but a function and its brackets
        // are one operand, and so are a base and its exponent. A pair of
        // brackets is an item of its own, whose signs end no operand here.
        let mut signs = 0;
        let mut next = item_from(cells, index + 1, cell.end);
        let pair = next.filter(|_| cell.unit);
        let depth = depth + pair.map_or(0, |first| encloses(&cells[first]));
        if let Some(table) = next.and_then(|first| table_after(cells, first, cell.end)) {
            piecewise = Some(table);
        }
        while let Some(item) = next {
            let (before, after) = match cells[item].node.kind() {
                NodeKind::Operator(sign) => match (sign.form(), sign.symbol()) {
                    (Form::Prefix, Symbol::Minus | Symbol::Not) => (signs, signs + 1),
                    (Form::Infix, Symbol::Application | Symbol::Caret) => (signs, signs),
                    (Form::Infix, _) => (0, 0),
                    _ => (signs, signs),
                },
                NodeKind::Hole(HoleKind::MissingOperator) => (0, 0),
                _ => (signs, signs),
            };
            depths[item] = depth + before;
            signs = after;
            next = item_from(cells, cells[item].end, cell.end);
        }
    }
    Ok(())
}

/// How many levels deeper than a pair of brackets or bars the nodes in it are
/// when `first` is its first sign: one in brackets that are typed and in bars,
/// but none in brackets that are only added and after a brace, whose table
/// counts for its cells.
fn encloses(first: &Cell) -> usize {
    let counts = growing(first).is_some_and(|sign| match sign.symbol() {
        Symbol::Bar => true,
        Symbol::LeftBracket => first.node.origin() != Origin::Frame,
        _ => false,
    });
    counts.into()
}

/// A formula while its nodes get their shapes.
pub(crate) struct Engine<'a> {
    pub(crate) metrics: &'a mut dyn MathMetrics,
    sizes: MathSizes,
    pub(crate) cells: Vec<Cell>,
    pub(crate) lists: Lists,
    glyphs: usize,
}

impl<'a> Engine<'a> {
    pub(crate) fn new(
        metrics: &'a mut dyn MathMetrics,
        sizes: MathSizes,
        cells: Vec<Cell>,
    ) -> Engine<'a> {
        Engine {
            metrics,
            sizes,
            lists: Lists::of(cells.len()),
            cells,
            glyphs: 0,
        }
    }
}

impl Engine<'_> {
    /// Gives every node its shape and its place in its parent. A loose node
    /// gets both from the row that its nodes stand in, and a sign that grows
    /// its shape. What is the same in `previous` comes from there.
    fn measure(&mut self, previous: Option<&MathBoxes>) -> Result<(), TooLarge> {
        let mut same = previous.map_or_else(Vec::new, |previous| self.same_nodes(previous));
        let mut end = self.cells.len();
        while let Some(index) = end.checked_sub(1) {
            if let Some(previous) = previous
                && let Some((own, old)) = same.pop_if(|(own, _)| self.cells[*own].end == end)
            {
                self.take(own, previous, old)?;
                end = own;
                continue;
            }
            let cell = &self.cells[index];
            if !cell.loose && !(cell.in_a_row && growing(cell).is_some()) {
                self.measure_node(index)?;
            }
            self.lists.fill(index);
            end = index;
        }
        Ok(())
    }

    /// Gives the node `index` its shape after all nodes below it, and these
    /// their places.
    fn measure_node(&mut self, index: usize) -> Result<(), TooLarge> {
        #[cfg(feature = "call-probes")]
        {
            self.lists.work.laid_out += 1;
        }
        let mut from = self.drawn();
        let node = self.cells[index].node.clone();
        let shape = match node.kind() {
            NodeKind::Number(digits) => self.token(index, digits)?,
            NodeKind::Identifier(name) => self.name(index, name.drawn())?,
            // One that stands alone has nothing to grow with.
            NodeKind::Operator(sign) if sign.is_stretchy() => self.grown(index, *sign, None)?,
            NodeKind::Operator(sign) => self.token(index, sign.drawn())?,
            NodeKind::Text(text) => self.text(index, text)?,
            NodeKind::Row(_) => {
                let shape = self.row(index)?;
                // What its signs that grow draw is theirs.
                from = self.drawn();
                shape
            }
            NodeKind::Fraction { .. } => self.fraction(index)?,
            NodeKind::SquareRoot(_) => self.root(index, index + 1, None)?,
            NodeKind::NthRoot { .. } => {
                let degree = index + 1;
                self.root(index, self.cells[degree].end, Some(degree))?
            }
            NodeKind::Superscript { .. } => {
                let base = index + 1;
                self.scripts(index, None, Some(self.cells[base].end))
            }
            NodeKind::Subscript { .. } => {
                let base = index + 1;
                self.scripts(index, Some(self.cells[base].end), None)
            }
            NodeKind::SubSuperscript { .. } => {
                let below = self.cells[index + 1].end;
                self.scripts(index, Some(below), Some(self.cells[below].end))
            }
            NodeKind::Table(table) => self.table(index, table.columns(), true),
            NodeKind::ConditionList(_) => self.table(index, 1, false),
            NodeKind::Hole(kind) => self.hole(index, *kind)?,
            NodeKind::Ellipsis(_) => self.token(index, "⋯")?,
            NodeKind::Badge(text) => self.text(index, text)?,
            NodeKind::ErrorMark(_) => {
                // Outside a row it takes the shape of what it is around.
                self.place(index + 1, 0, 0);
                let shape = self.cells[index + 1].shape;
                self.underline(index, &shape)?;
                shape
            }
            _ => self.text(index, &node.linear_text())?,
        };
        self.finish(index, from, shape);
        Ok(())
    }

    /// The number of the things that are drawn so far, for [`Engine::finish`].
    pub(crate) fn drawn(&self) -> usize {
        self.lists.parts.len()
    }

    /// Gives the node `index` the shape `shape`. It draws everything from the
    /// place `from` in the list on.
    pub(crate) fn finish(&mut self, index: usize, from: usize, shape: Shape) {
        self.cells[index].shape = Shape {
            parts: (from, self.lists.parts.len()),
            ..shape
        };
    }

    /// The size of the node `index`, in 1/64 pixel.
    pub(crate) fn size(&self, index: usize) -> i32 {
        self.sizes.at(self.cells[index].style.level).units()
    }

    /// The glyph for `c` at the script level `level`.
    pub(crate) fn glyph(&mut self, c: char, level: u8) -> MathGlyph {
        #[cfg(feature = "call-probes")]
        {
            self.lists.work.glyphs += 1;
        }
        self.metrics.glyph(c, level)
    }

    /// The design units of the font `font` that make its size.
    pub(crate) fn units(&self, font: u8) -> i64 {
        i64::from(self.metrics.units_per_em(font)).max(1)
    }

    /// The constant `constant` at the size `size`.
    pub(crate) fn constant(&self, constant: MathConstant, size: i32) -> i32 {
        fx(self.metrics.constant(constant).into(), size, self.units(0))
    }

    /// The reach of the ink of `glyph`, or none when it draws nothing.
    pub(crate) fn reach(&mut self, glyph: MathGlyph, size: i32) -> Option<Reach> {
        let ink = self.metrics.ink(glyph, Fx::from_units(size));
        let (width, height) = (ink.size().width(), ink.size().height());
        if width == Fx::ZERO || height == Fx::ZERO {
            return None;
        }
        // The bounds have `y` growing down. Both numbers are cut before they
        // are subtracted.
        let top = bound(ink.origin().y.units().saturating_neg());
        let height = height.units().min(2 * MOST);
        Some(Reach {
            top,
            bottom: bound(top - height),
        })
    }

    /// The kern of the glyph `edge` at its corner `corner` for a script that
    /// meets it `height` above its baseline, 0 where no glyph stands.
    pub(crate) fn kern(&self, edge: Option<Edge>, corner: Corner, height: i32) -> i32 {
        let Some(Edge { glyph, size, rise }) = edge else {
            return 0;
        };
        let units = self.units(glyph.font);
        // The same rounding as from design units, with the em and its units
        // the other way round.
        let height = fx((height - rise).into(), units as i32, size.into());
        fx(self.metrics.kern(glyph, corner, height).into(), size, units)
    }

    /// Puts the node `index` into its parent, `left` from its left end and
    /// `rise` above its baseline.
    pub(crate) fn place(&mut self, index: usize, left: i32, rise: i32) {
        self.cells[index].left = left;
        self.cells[index].rise = rise;
    }

    /// Adds `part` to what is drawn, for the node that is being measured.
    pub(crate) fn draw(&mut self, part: Drawn) -> Result<(), TooLarge> {
        self.glyphs += match part {
            Drawn::Glyph { .. } => 1,
            Drawn::Stack {
                pieces: (from, to), ..
            } => to - from,
            Drawn::Rule(_) | Drawn::Hole(_) => 0,
        };
        if self.glyphs > MAX_GLYPHS {
            return Err(TooLarge::Glyphs);
        }
        self.lists.parts.push(part);
        Ok(())
    }
}
