//! Breaking formulas that are too wide into lines.
//!
//! A formula is laid out in one line first. After a break everything moves as
//! a whole to the left and down, so the shapes of the nodes and their places
//! in their rows are the same in one line and in several, and an earlier
//! layout serves for a layout of another width.

use core::iter;

use kosmo_math_model::presentation::{NodeKind, PresentationTree};
use kosmo_types::Fx;

use crate::boxes::MathBoxes;
use crate::metrics::MathMetrics;
use crate::sizes::{MOST, MathSizes, bound, fx, pixels_up};
use crate::tree::{Cell, Reach, TooLarge, item_from, layout, table_after};

/// Formulas that are set together in a width, such as the value and the
/// condition of a result.
#[derive(Debug)]
pub struct Fitted {
    /// The boxes of each formula, in the order of the trees.
    pub formulas: Vec<MathBoxes>,
    /// Whether all of them have the sizes one step smaller, since in the sizes
    /// that were asked for a line of one was too wide.
    pub is_smaller: bool,
    /// Whether a line of one is wider than the width also in these sizes,
    /// since nothing in it can be broken. Whoever draws them scrolls to the
    /// side.
    pub is_wider: bool,
    /// Total nodes laid out across all passes of [`fit`], including a first
    /// pass whose boxes were discarded when `fit` stepped down to smaller sizes.
    #[cfg(feature = "call-probes")]
    laid_out: u64,
}

impl PartialEq for Fitted {
    fn eq(&self, other: &Fitted) -> bool {
        self.formulas == other.formulas
            && self.is_smaller == other.is_smaller
            && self.is_wider == other.is_wider
    }
}

impl Eq for Fitted {}

impl Fitted {
    /// Total nodes laid out across all passes of [`fit`], including a first
    /// pass discarded when `fit` stepped down to smaller sizes. It exists only
    /// with the feature `call-probes`, which only the command line turns on.
    #[cfg(feature = "call-probes")]
    pub fn laid_out(&self) -> u64 {
        self.laid_out
    }
}

/// Sets the formulas `trees` so that no line of them is wider than `width`, as
/// far as that is possible, with the metrics `metrics`.
///
/// In a formula that is wider, a line ends before the last of
/// [`PresentationTree::line_breaks`] up to which it fits, or before the first
/// one when it does not fit up to any. The next line starts with that sign, one
/// em to the right of the first line, and without the space before the sign.
/// Its ink is as far below that of the line before it as in a list of
/// conditions. Each condition of a list is broken by itself. A space that was
/// typed before the sign stays where it is, in the middle of the gap behind the
/// line above, so a line of an edited formula can be that much wider.
///
/// When a line of any formula is still too wide, all are set in the
/// [smaller](MathSizes::smaller) sizes, and broken anew.
///
/// Each formula has the limits of [`layout`](crate::layout()). It is also too
/// large when it reaches 2^18 pixels, in one line to the right or down, or in its
/// lines down: every length is cut there, so the parts beyond it would be drawn
/// over each other. This goes by the sizes that are asked for, also when the
/// formula would be set smaller and is not cut then.
///
/// `previous` holds an earlier layout for each of the first formulas, in one line
/// or in several and in any sizes, for which the same holds as there.
pub fn fit(
    trees: &[&PresentationTree],
    sizes: MathSizes,
    width: Fx,
    metrics: &mut dyn MathMetrics,
    previous: &[&MathBoxes],
) -> Result<Fitted, TooLarge> {
    #[cfg(feature = "call-probes")]
    let mut laid_out: u64 = 0;
    let mut set = |sizes| {
        let mut formulas = Vec::with_capacity(trees.len());
        let mut fits = true;
        for (index, tree) in trees.iter().enumerate() {
            let previous = previous.get(index).copied();
            let mut boxes = layout(tree, sizes, metrics, previous)?;
            #[cfg(feature = "call-probes")]
            {
                laid_out = laid_out.saturating_add(boxes.work().laid_out as u64);
            }
            if is_cut(&boxes) {
                return Err(TooLarge::Size);
            }
            if boxes.size().width() > width {
                let units = i64::from(metrics.units_per_em(0)).max(1);
                let size = sizes.at(0).units();
                let between = fx(metrics.x_height().into(), size, units);
                let breaks = tree.line_breaks();
                let broken = boxes.broken(&breaks, width.units(), between);
                if is_cut(&broken) {
                    return Err(TooLarge::Size);
                }
                fits &= broken.size().width() <= width;
                boxes = broken;
            }
            formulas.push(boxes);
        }
        Ok((formulas, fits))
    };
    let (formulas, fits) = set(sizes)?;
    if fits {
        return Ok(Fitted {
            formulas,
            is_smaller: false,
            is_wider: false,
            #[cfg(feature = "call-probes")]
            laid_out,
        });
    }
    let (formulas, fits) = set(sizes.smaller())?;
    Ok(Fitted {
        formulas,
        is_smaller: true,
        is_wider: !fits,
        #[cfg(feature = "call-probes")]
        laid_out,
    })
}

/// Whether a part of `boxes` may be at the largest coordinate instead of behind
/// it.
fn is_cut(boxes: &MathBoxes) -> bool {
    let size = boxes.size();
    size.width().max(size.height()).units() >= MOST
}

/// A line of a formula that is broken, or a condition of a list in which one
/// is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Line {
    /// The number of its first node, which is the number of the line. All
    /// nodes up to the next line are on it or in a node that is.
    pub(crate) first: usize,
    /// The number of the node that is broken: the root or a condition.
    pub(crate) formula: usize,
    /// How far its nodes are to the right of where they are in one line.
    pub(crate) right: i32,
    /// How far they are below that.
    pub(crate) down: i32,
    /// How far to the right it reaches.
    pub(crate) end: i32,
}

/// The lines of a formula that is broken, from the first one. There are none
/// when nothing is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Lines(Vec<Line>);

impl Lines {
    pub(crate) fn iter(&self) -> impl Iterator<Item = &Line> {
        self.0.iter()
    }

    /// The line that the node `index` starts on. The root of a list is on none.
    pub(crate) fn at(&self, index: usize) -> Option<&Line> {
        let after = self.0.partition_point(|line| line.first <= index);
        self.0.get(after.checked_sub(1)?)
    }

    /// How far to the right and down the node `index` is moved.
    pub(crate) fn shift(&self, index: usize) -> (i32, i32) {
        self.at(index)
            .map_or((0, 0), |line| (line.right, line.down))
    }

    /// Whether the nodes from `index` up to `end` are on more than one line.
    pub(crate) fn part(&self, index: usize, end: usize) -> bool {
        let first = |index| self.at(index).map(|line| line.first);
        first(index) != first(end - 1)
    }

    /// The line of the node `index`, when `line` is the one that it would be on
    /// or any other of the same formula. A line in a node, such as that of a
    /// numerator, is not broken.
    pub(crate) fn of(&self, line: usize, index: usize) -> usize {
        match self.at(index) {
            Some(own) if self.is_line(line) => own.first,
            _ => line,
        }
    }

    /// The node that is broken when `line` is one of its lines, and otherwise
    /// `line`, which is the first node of the line.
    pub(crate) fn formula_of(&self, line: usize) -> usize {
        match self.at(line) {
            Some(own) if own.first == line => own.formula,
            _ => line,
        }
    }

    fn is_line(&self, line: usize) -> bool {
        self.at(line).is_some_and(|own| own.first == line)
    }
}

/// Something that stands in the outermost row of a formula and is drawn.
struct Item {
    index: usize,
    left: i32,
    right: i32,
    /// How far to the right a line reaches that ends with it, without what
    /// stands before it.
    end: i32,
    reach: Option<Reach>,
    /// Whether a line can start with it.
    starts: bool,
}

impl MathBoxes {
    /// The formula, which is in one line, broken before some of `breaks` so
    /// that its lines are not wider than `width`, as far as that is possible.
    /// Between the ink of two lines there is the height `between`.
    fn broken(self, breaks: &[usize], width: i32, between: i32) -> MathBoxes {
        let MathBoxes {
            sizes,
            boxes,
            lists,
            ..
        } = self;
        let cells: Vec<Cell> = boxes.into_iter().map(|own| own.cell).collect();
        let lines = lines_of(&cells, sizes, breaks, width, between);
        MathBoxes::placed(cells, lists, sizes, lines)
    }
}

/// The lines of the formula with the nodes `cells`, for [`MathBoxes::broken`].
fn lines_of(cells: &[Cell], sizes: MathSizes, breaks: &[usize], width: i32, between: i32) -> Lines {
    let is_list = |cell: &Cell| matches!(cell.node.kind(), NodeKind::ConditionList(_));
    let mut formulas = vec![0];
    if let Some(list) = cells.first().filter(|root| is_list(root)) {
        let next = |index: &usize| Some(cells[*index].end).filter(|end| *end < list.end);
        let first = Some(1).filter(|first| *first < list.end);
        formulas = iter::successors(first, next).collect();
    }
    let count = formulas.len();
    let mut lines: Vec<Line> = Vec::new();
    // How far the last line is below the first, and its ink.
    let mut last: Option<(i32, Reach)> = None;
    for formula in formulas {
        let size = sizes.at(cells[formula].style.level).units();
        let items = items_of(cells, formula, size, breaks);
        let mut from = 0;
        loop {
            let first = items.get(from).filter(|_| from > 0);
            let right = first.map_or(0, |item| bound(size - item.left));
            let (to, end) = line_from(&items, from, right, width);
            let ink = items[from..to]
                .iter()
                .fold(None, |ink, item| Reach::joined(ink, item.reach))
                .unwrap_or(Reach { top: 0, bottom: 0 });
            let drop = last.map_or(0, |(drop, above)| {
                bound(drop + pixels_up(bound(ink.top - above.bottom + between)))
            });
            last = Some((drop, ink));
            lines.push(Line {
                first: first.map_or(formula, |item| item.index),
                formula,
                right,
                // In one line a condition is that far below the first one.
                down: bound(drop + cells[formula].rise),
                end,
            });
            from = to;
            if from >= items.len() {
                break;
            }
        }
    }
    if lines.len() == count {
        lines.clear();
    }
    Lines(lines)
}

/// What stands in the outermost row of the formula `formula`, or it alone, from
/// the left end of the formula. Its size is `size`.
fn items_of(cells: &[Cell], formula: usize, size: i32, breaks: &[usize]) -> Vec<Item> {
    let own = &cells[formula];
    let (from, to) = if own.is_open() {
        (formula + 1, own.end)
    } else {
        (formula, formula + 1)
    };
    let mut items = Vec::new();
    let mut next = item_from(cells, from, to);
    while let Some(index) = next {
        let cell = &cells[index];
        next = item_from(cells, cell.end, to);
        if cell.shape.blank {
            continue;
        }
        // A loose node measures the places of its nodes from itself.
        let around = iter::successors(Some(index), |inside| cells[*inside].parent);
        let left = around
            .take_while(|inside| *inside != formula)
            .fold(0, |left, inside| bound(left + cells[inside].left));
        let right = bound(left + cell.shape.width);
        let behind = fx(slots_at_end(cells, index), size, 18);
        items.push(Item {
            index,
            left,
            right,
            end: bound(right + cell.shape.italic.max(behind)),
            reach: cell.shape.reach,
            starts: breaks.binary_search(&index).is_ok(),
        });
    }
    items
}

/// How many roots and tables there are at most, each in the one before, that
/// the node `index` ends with. A cursor after each is 1/18 em behind those in
/// it.
fn slots_at_end(cells: &[Cell], index: usize) -> i64 {
    let is_root =
        |kind: &NodeKind| matches!(kind, NodeKind::SquareRoot(_) | NodeKind::NthRoot { .. });
    let end = cells[index].end;
    let is_piecewise = item_from(cells, index + 1, end)
        .is_some_and(|first| cells[index].unit && table_after(cells, first, end).is_some());
    if !is_root(cells[index].node.kind()) && !is_piecewise {
        return 0;
    }
    // The places after the ones that the next node is in.
    let mut open: Vec<usize> = Vec::new();
    let mut most = 0;
    for (index, cell) in cells.iter().enumerate().take(end).skip(index) {
        while open.pop_if(|end| *end <= index).is_some() {}
        let kind = cell.node.kind();
        if is_root(kind) || matches!(kind, NodeKind::Table(_)) {
            open.push(cell.end);
            most = most.max(open.len());
        }
    }
    // There are at most as many as levels of a tree.
    i64::try_from(most).unwrap_or(0)
}

/// The place after the last of the `items` on the line that starts with the
/// one at `from`, and how far to the right the line reaches when its items
/// are `right` to the right of their places in one line.
fn line_from(items: &[Item], from: usize, right: i32, width: i32) -> (usize, i32) {
    let mut line = None;
    let mut most = 0;
    for (index, item) in items.iter().enumerate().skip(from) {
        most = most.max(bound(item.right + right));
        let to = index + 1;
        if items.get(to).is_some_and(|next| !next.starts) {
            continue;
        }
        let end = most.max(bound(item.end + right));
        if end > width {
            return line.unwrap_or((to, end));
        }
        line = Some((to, end));
    }
    line.unwrap_or((items.len(), most))
}
