//! Drawing a presentation tree in characters, one in each cell of a grid.
//!
//! The characters and the places of the parts are those of the section
//! "Character grid" of `docs/architecture.md`. Nothing here knows a font: a
//! grid is for a terminal, whose characters all have the same width.
//!
//! The nodes that wait are a list, not calls inside each other, so a tree of
//! [`MAX_LEVELS`](super::MAX_LEVELS) levels needs no more stack than a small
//! one.

use core::iter;

use super::{Form, Identifier, Node, NodeKind, Operator, PresentationTree, Symbol, visible_form};

/// The spaces between two columns of a table.
const COLUMN_GAP: usize = 2;

/// The spaces between a piecewise value and what stands to its right. More than
/// between two columns, so that a fraction or a root with a degree, which
/// reaches into the rows of the conditions, does not look like a part of one.
const PIECEWISE_GAP: usize = 3;

/// How far a line of a formula that goes on is to the right of its first one.
const INDENT: usize = 2;

/// The line of a fraction while its parts are put together. In ASCII it becomes
/// `-` only in the finished grid, so that until then it is no minus sign.
const LINE: char = '─';

/// The characters that a [`CharacterGrid`] is drawn with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Charset {
    /// The printable characters of ASCII. A sign that is not among them is
    /// written as it is typed, such as `<=`, and the connectives as the words
    /// `and`, `or` and `not`. The signs ± and ≈, which cannot be typed, are
    /// `+/-` and `~`.
    #[default]
    Ascii,
    /// The signs of mathematical notation, and box-drawing characters for
    /// lines and tall brackets. A terminal has to draw each of them in one
    /// cell. Some are of ambiguous width, such as `≤` and `─`, and a terminal
    /// that is set to draw those in two cells needs the other set.
    Unicode,
}

impl Charset {
    fn pick<T>(self, ascii: T, unicode: T) -> T {
        match self {
            Charset::Ascii => ascii,
            Charset::Unicode => unicode,
        }
    }

    /// The characters of a bracket that grows with what it encloses, or `None`
    /// for a sign that never does.
    const fn strokes(self, symbol: Symbol) -> Option<Strokes> {
        let [alone, top, middle, bottom, other] = match (self, symbol) {
            (Charset::Ascii, Symbol::LeftBracket) => ['(', '/', '|', '\\', '|'],
            (Charset::Ascii, Symbol::RightBracket) => [')', '\\', '|', '/', '|'],
            (Charset::Ascii, Symbol::LeftBrace) => ['{'; 5],
            (Charset::Unicode, Symbol::LeftBracket) => ['(', '⎛', '⎜', '⎝', '⎜'],
            (Charset::Unicode, Symbol::RightBracket) => [')', '⎞', '⎟', '⎠', '⎟'],
            (Charset::Unicode, Symbol::LeftBrace) => ['{', '⎧', '⎨', '⎩', '⎪'],
            (_, Symbol::Bar) => ['|'; 5],
            _ => return None,
        };
        Some(Strokes {
            alone,
            top,
            middle,
            bottom,
            other,
        })
    }
}

/// The characters of a bracket, from the top to the bottom.
#[derive(Clone, Copy)]
struct Strokes {
    /// In one row.
    alone: char,
    top: char,
    /// In the row of the baseline, when that is neither the first nor the last.
    middle: char,
    bottom: char,
    /// In every other row.
    other: char,
}

impl Strokes {
    /// The bracket with `above` rows above its baseline and `below` under it.
    fn drawn(self, above: usize, below: usize) -> Drawn {
        let last = above + below;
        let stroke = |row: usize| match row {
            _ if last == 0 => self.alone,
            0 => self.top,
            _ if row == last => self.bottom,
            _ if row == above => self.middle,
            _ => self.other,
        };
        Drawn {
            rows: (0..=last).map(|row| vec![stroke(row)]).collect(),
            width: 1,
            baseline: above,
            // Only a table stands after a brace.
            after: self.alone == '{',
            ..Drawn::nothing()
        }
    }
}

/// A formula drawn in characters: rows of the same number of characters, each
/// of which takes one cell of a terminal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CharacterGrid {
    rows: Vec<String>,
    columns: usize,
    baseline: usize,
}

impl CharacterGrid {
    /// `tree` in the characters of `charset`, or `None` when it needs more
    /// than `columns` columns or `rows` rows.
    ///
    /// A character of a text that is not in ASCII is drawn as its
    /// [`visible_form`] with both sets, since how many cells it takes is not
    /// known. So is a control character, which no tree of a line or of a
    /// result has.
    ///
    /// With the feature `call-probes`, which only the command line turns on,
    /// each call records the call probe `kosmo-math-model::draw` of
    /// `kosmo-testkit`; without it no probe code is compiled.
    ///
    /// ```
    /// use kosmo_math_model::presentation::{CharacterGrid, Charset, PresentationTree};
    /// use kosmo_math_model::{EditBuffer, Start};
    ///
    /// let mut line = EditBuffer::new();
    /// line.insert_text("(x + 1)/2 <= pi")?;
    /// let tree = PresentationTree::of_line(&line.snapshot().content(), Start::Condition);
    /// let draw = |charset, columns| CharacterGrid::draw(&tree, charset, columns, 40);
    /// let rows = |charset| draw(charset, 80).map(|grid| grid.rows().join("\n"));
    /// assert_eq!(
    ///     rows(Charset::Ascii).as_deref(),
    ///     Some(" x + 1       \n------- <= pi\n   2         ")
    /// );
    /// assert_eq!(
    ///     rows(Charset::Unicode).as_deref(),
    ///     Some(" x + 1     \n─────── ≤ π\n   2       ")
    /// );
    /// assert_eq!(draw(Charset::Ascii, 12), None);
    /// # Ok::<(), kosmo_math_model::Rejected>(())
    /// ```
    pub fn draw(
        tree: &PresentationTree,
        charset: Charset,
        columns: usize,
        rows: usize,
    ) -> Option<CharacterGrid> {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-math-model::draw");
        let pen = Pen {
            charset,
            columns,
            rows,
        };
        pen.tree(tree.root()).map(|drawn| pen.finished(drawn))
    }

    /// `tree` as [`CharacterGrid::draw`] draws it when that fits, and otherwise
    /// with each formula that is too wide broken into lines, or `None` when it
    /// needs more than `columns` columns or `rows` rows also then.
    ///
    /// A line ends before one of [`PresentationTree::line_breaks`], the last
    /// one that it has room for. The next line starts with the sign, two
    /// columns to the right of the first line. The lines are as far apart as
    /// the conditions of a list.
    ///
    /// With the feature `call-probes` each call records the same call probe as
    /// [`CharacterGrid::draw`].
    ///
    /// ```
    /// use kosmo_math_model::presentation::{CharacterGrid, Charset, PresentationTree};
    /// use kosmo_math_model::{EditBuffer, Start};
    ///
    /// let mut line = EditBuffer::new();
    /// line.insert_text("alpha + beta - gamma*delta")?;
    /// let tree = PresentationTree::of_line(&line.snapshot().content(), Start::Input);
    /// let draw = |columns| CharacterGrid::draw_lines(&tree, Charset::Ascii, columns, 40);
    /// let grid = draw(16).expect("two lines");
    /// assert_eq!(grid.rows(), ["alpha + beta   ", "  - gamma*delta"]);
    /// assert_eq!(draw(8), None);
    /// # Ok::<(), kosmo_math_model::Rejected>(())
    /// ```
    pub fn draw_lines(
        tree: &PresentationTree,
        charset: Charset,
        columns: usize,
        rows: usize,
    ) -> Option<CharacterGrid> {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-math-model::draw");
        let pen = Pen {
            charset,
            columns,
            rows,
        };
        let drawn = pen.tree(tree.root()).or_else(|| pen.lines(tree))?;
        Some(pen.finished(drawn))
    }

    /// The rows from the top to the bottom, each filled with spaces up to the
    /// width of the grid. There are none when the tree draws nothing.
    pub fn rows(&self) -> &[String] {
        &self.rows
    }

    /// The number of characters of each row.
    pub const fn columns(&self) -> usize {
        self.columns
    }

    /// The row in which text beside the formula stands, from 0 at the top.
    pub const fn baseline(&self) -> usize {
        self.baseline
    }
}

/// A part of the formula in rows of the same length. What draws nothing has no
/// rows.
#[derive(Clone)]
struct Drawn {
    rows: Vec<Vec<char>>,
    width: usize,
    /// The row that is aligned with those of the parts beside it.
    baseline: usize,
    /// Whether there is a space between it and what stands before it.
    before: bool,
    /// Whether there is a space between it and what stands after it.
    after: bool,
    /// Whether a piecewise value reaches its right side, where no bracket
    /// closes it.
    is_open: bool,
}

impl Drawn {
    /// What a node without characters draws.
    const fn nothing() -> Drawn {
        Drawn {
            rows: Vec::new(),
            width: 0,
            baseline: 0,
            before: false,
            after: false,
            is_open: false,
        }
    }

    /// One row, or nothing when there are no characters.
    fn line(row: Vec<char>) -> Drawn {
        let mut drawn = Drawn::nothing();
        if !row.is_empty() {
            drawn.width = row.len();
            drawn.rows.push(row);
        }
        drawn
    }

    const fn height(&self) -> usize {
        self.rows.len()
    }

    /// Whether it ends with a minus sign that would look like a part of the
    /// line of a fraction with which `next` starts, whatever the line is in.
    fn runs_into(&self, next: &Drawn) -> bool {
        let last = self.rows.get(self.baseline).and_then(|row| row.last());
        let first = next.rows.get(next.baseline).and_then(|row| row.first());
        matches!(last, Some('-' | '−')) && first == Some(&LINE)
    }

    /// The number of rows under the baseline.
    const fn below(&self) -> usize {
        self.height().saturating_sub(self.baseline + 1)
    }
}

/// A part with the column and the row of its top left corner.
type Placed = (usize, usize, Drawn);

/// What draws a tree. Each function gives `None` as soon as a part is larger
/// than the whole may be.
struct Pen {
    charset: Charset,
    columns: usize,
    rows: usize,
}

/// A node that is still to be drawn.
enum Step<'a> {
    /// With its children before it.
    Enter(&'a Node),
    /// From its children, which are the last ones that were drawn.
    Leave(&'a Node),
    /// After a child of a row: the row is given up as soon as it is too long,
    /// so that little of a long sum is drawn in vain.
    Beside,
}

impl Pen {
    /// The grid of what is drawn.
    fn finished(&self, drawn: Drawn) -> CharacterGrid {
        let written = |c| match c {
            LINE => self.charset.pick('-', LINE),
            _ => c,
        };
        let row = |row: Vec<char>| row.into_iter().map(written).collect();
        CharacterGrid {
            rows: drawn.rows.into_iter().map(row).collect(),
            columns: drawn.width,
            baseline: drawn.baseline,
        }
    }

    /// `tree` with each of its formulas in as many lines as it needs.
    fn lines(&self, tree: &PresentationTree) -> Option<Drawn> {
        let breaks = tree.line_breaks();
        let mut lines = Vec::new();
        for (number, formula) in tree.formulas() {
            if let Some(line) = self.tree(formula) {
                lines.push(line);
            } else {
                self.break_formula(formula, number, &breaks, &mut lines)?;
            }
            if lines.len() > self.rows {
                return None;
            }
        }
        self.conditions(lines)
    }

    /// Adds the lines of `formula`, whose node has the number `number`, to
    /// `lines`, or `None` when a part between two of `breaks` is too wide.
    fn break_formula(
        &self,
        formula: &Node,
        number: usize,
        breaks: &[usize],
        lines: &mut Vec<Drawn>,
    ) -> Option<()> {
        // The nodes that stand side by side, the parts of a row with a break
        // in it instead of the row, and the places of those that can start a
        // line.
        let (mut nodes, mut starts) = (Vec::new(), Vec::new());
        let mut waiting = vec![(formula, number)];
        while let Some((node, number)) = waiting.pop() {
            let after = breaks.partition_point(|place| *place <= number);
            let has_break = breaks
                .get(after)
                .is_some_and(|place| *place < number + node.count());
            if let (NodeKind::Row(_), true) = (node.kind(), has_break) {
                let first = waiting.len();
                waiting.extend(node.children().scan(number + 1, |next, child| {
                    let number = *next;
                    *next += child.count();
                    Some((child, number))
                }));
                if let Some(children) = waiting.get_mut(first..) {
                    children.reverse();
                }
                continue;
            }
            if breaks.binary_search(&number).is_ok() {
                starts.push(nodes.len());
            }
            nodes.push(node.clone());
        }
        starts.push(nodes.len());
        let parts: Vec<Drawn> = nodes
            .iter()
            .map(|node| self.tree(node))
            .collect::<Option<_>>()?;

        let mut ends = starts.into_iter().peekable();
        let mut from = 0;
        while from < nodes.len() {
            let indent = if from == 0 { 0 } else { INDENT };
            let pen = Pen {
                columns: self.columns.checked_sub(indent)?,
                ..*self
            };
            // The longest line that fits.
            let mut line = None;
            while let Some(end) = ends.peek().copied() {
                let longer = pen.row(nodes.get(from..end)?, parts.get(from..end)?.to_vec());
                let Some(longer) = longer else {
                    break;
                };
                line = Some((longer, end));
                ends.next();
            }
            let (line, end) = line?;
            let (width, height, baseline) = (line.width + indent, line.height(), line.baseline);
            lines.push(self.place(width, height, baseline, vec![(indent, 0, line)])?);
            if lines.len() > self.rows {
                return None;
            }
            from = end;
        }
        Some(())
    }

    /// The whole tree under `root`.
    fn tree(&self, root: &Node) -> Option<Drawn> {
        let mut drawn: Vec<Drawn> = Vec::new();
        // The width of each row around the step, without its spaces.
        let mut widths: Vec<usize> = Vec::new();
        let mut steps = vec![Step::Enter(root)];
        while let Some(step) = steps.pop() {
            match step {
                Step::Enter(node) => {
                    if fewest_rows(node) > self.rows {
                        return None;
                    }
                    steps.push(Step::Leave(node));
                    let first = steps.len();
                    if matches!(node.kind(), NodeKind::Row(_)) {
                        widths.push(0);
                        let beside = |child| [Step::Enter(child), Step::Beside];
                        steps.extend(node.children().flat_map(beside));
                    } else {
                        steps.extend(node.children().map(Step::Enter));
                    }
                    if let Some(children) = steps.get_mut(first..) {
                        children.reverse();
                    }
                }
                Step::Beside => {
                    let width = widths.last_mut()?;
                    *width += drawn.last()?.width;
                    if *width > self.columns {
                        return None;
                    }
                }
                Step::Leave(node) => {
                    if matches!(node.kind(), NodeKind::Row(_)) {
                        widths.pop();
                    }
                    let first = drawn.len().checked_sub(node.children().count())?;
                    let children = drawn.split_off(first);
                    drawn.push(self.node(node, children)?);
                }
            }
        }
        drawn.pop()
    }

    /// `node`, made of its children in reading order.
    fn node(&self, node: &Node, children: Vec<Drawn>) -> Option<Drawn> {
        match node.kind() {
            NodeKind::Number(text) | NodeKind::Text(text) => self.text(text),
            NodeKind::Identifier(name) => self.name(name),
            NodeKind::Operator(operator) => self.sign(*operator),
            NodeKind::Row(nodes) => self.row(nodes, children),
            NodeKind::Fraction { .. } => {
                let [numerator, denominator] = exactly(children)?;
                self.fraction(numerator, denominator)
            }
            NodeKind::SquareRoot(_) => {
                let [radicand] = exactly(children)?;
                self.root(Drawn::nothing(), radicand)
            }
            NodeKind::NthRoot { .. } => {
                let [degree, radicand] = exactly(children)?;
                self.root(degree, radicand)
            }
            NodeKind::Superscript { .. } => {
                let [base, exponent] = exactly(children)?;
                self.scripts(base, Drawn::nothing(), exponent)
            }
            NodeKind::Subscript { .. } => {
                let [base, subscript] = exactly(children)?;
                self.scripts(base, subscript, Drawn::nothing())
            }
            NodeKind::SubSuperscript { .. } => {
                let [base, subscript, exponent] = exactly(children)?;
                self.scripts(base, subscript, exponent)
            }
            NodeKind::Table(table) => self.table(children, table.columns()),
            NodeKind::Hole(_) => self.characters(self.charset.pick("[]", "□")),
            NodeKind::Ellipsis(_) => self.characters(self.charset.pick("...", "⋯")),
            NodeKind::ConditionList(_) => self.conditions(children),
            NodeKind::Badge(text) => self.badge(text),
            NodeKind::ErrorMark(_) => {
                let [marked] = exactly(children)?;
                self.marked(marked)
            }
        }
    }

    fn characters(&self, text: &str) -> Option<Drawn> {
        self.line(text.chars().collect())
    }

    fn line(&self, row: Vec<char>) -> Option<Drawn> {
        let fits = row.len() <= self.columns && self.rows > 0;
        fits.then(|| Drawn::line(row))
    }

    /// The characters of a source. Typed spaces draw nothing.
    fn text(&self, text: &str) -> Option<Drawn> {
        let mut row = Vec::new();
        if text.bytes().all(|byte| byte == b' ') {
            return self.line(row);
        }
        for c in text.chars() {
            if c == ' ' || c.is_ascii_graphic() {
                row.push(c);
            } else {
                row.extend(visible_form(c).chars());
            }
            if row.len() > self.columns {
                return None;
            }
        }
        self.line(row)
    }

    fn name(&self, name: &Identifier) -> Option<Drawn> {
        let (written, drawn) = (name.written(), name.drawn());
        if written == drawn {
            return self.text(written);
        }
        self.characters(self.charset.pick(written, drawn))
    }

    fn sign(&self, operator: Operator) -> Option<Drawn> {
        let (symbol, drawn) = (operator.symbol(), operator.drawn());
        let ascii = match symbol {
            _ if drawn.is_ascii() => drawn,
            Symbol::And => "and",
            Symbol::Or => "or",
            Symbol::Not => "not",
            _ => symbol.written(),
        };
        let mut sign = self.characters(self.charset.pick(ascii, drawn))?;
        sign.before = operator.is_spaced() && symbol != Symbol::Comma;
        // A word is parted from what it denies, and ¬ is not.
        let is_word = symbol == Symbol::Not && self.charset == Charset::Ascii;
        sign.after = operator.is_spaced() || is_word;
        Some(sign)
    }

    fn badge(&self, text: &str) -> Option<Drawn> {
        let mut badge = self.text(&format!("[{text}]"))?;
        badge.before = true;
        Some(badge)
    }

    /// Parts side by side, their baselines in one row: `parts` shows `nodes`.
    fn row(&self, nodes: &[Node], parts: Vec<Drawn>) -> Option<Drawn> {
        // The brackets of a pair were drawn as the signs that they are, in one
        // row, and are as tall as what is between them.
        let above = parts.iter().map(|part| part.baseline).max().unwrap_or(0);
        let below = parts.iter().map(Drawn::below).max().unwrap_or(0);
        let mut placed: Vec<Placed> = Vec::new();
        let (mut left, mut before, mut after, mut is_open) = (0, false, false, false);
        let mut previous = None;
        for (node, part) in nodes.iter().zip(parts) {
            let strokes = self.strokes_of(node);
            let part = strokes.map_or(part, |strokes| strokes.drawn(above, below));
            if part.width == 0 {
                continue;
            }
            if placed.is_empty() {
                before = part.before;
            } else if is_open && !is_closing(node) {
                left += PIECEWISE_GAP;
            } else if after
                || part.before
                || placed
                    .last()
                    .is_some_and(|(.., last)| last.runs_into(&part))
            {
                left += 1;
            }
            let is_table = matches!(node.kind(), NodeKind::Table(_));
            is_open = part.is_open || (is_table && previous.is_some_and(is_brace));
            after = part.after;
            previous = Some(node);
            let width = part.width;
            placed.push((left, above - part.baseline, part));
            left += width;
        }
        if placed.is_empty() {
            return Some(Drawn::nothing());
        }
        let mut row = self.place(left, above + 1 + below, above, placed)?;
        (row.before, row.after, row.is_open) = (before, after, is_open);
        Some(row)
    }

    /// The characters of `node` when it is a bracket of a pair.
    fn strokes_of(&self, node: &Node) -> Option<Strokes> {
        match node.kind() {
            NodeKind::Operator(sign) if sign.is_stretchy() => self.charset.strokes(sign.symbol()),
            _ => None,
        }
    }

    /// The line is two characters longer than the longer one of its sides, so
    /// that the line of a fraction is longer than those inside it.
    fn fraction(&self, over: Drawn, under: Drawn) -> Option<Drawn> {
        let width = over.width.max(under.width) + 2;
        let is_open = over.is_open || under.is_open;
        let line = self.line(vec![LINE; width])?;
        let baseline = over.height();
        let height = baseline + 1 + under.height();
        let centered = |part: &Drawn| (width - part.width) / 2;
        let parts = vec![
            (centered(&over), 0, over),
            (0, baseline, line),
            (centered(&under), baseline + 1, under),
        ];
        let mut fraction = self.place(width, height, baseline, parts)?;
        fraction.is_open = is_open;
        Some(fraction)
    }

    /// The scripts stand to the right of the base, one wholly above it and the
    /// other wholly under it. What follows stands beside the base too, only as
    /// far from it as the scripts are wide.
    fn scripts(&self, base: Drawn, subscript: Drawn, exponent: Drawn) -> Option<Drawn> {
        let (left, top) = (base.width, exponent.height());
        let under = top + base.height();
        let width = left + subscript.width.max(exponent.width);
        let height = under + subscript.height();
        let baseline = top + base.baseline;
        let is_open = base.is_open || exponent.is_open || subscript.is_open;
        let parts = vec![
            (left, 0, exponent),
            (0, top, base),
            (left, under, subscript),
        ];
        let mut scripts = self.place(width, height, baseline, parts)?;
        scripts.is_open = is_open;
        Some(scripts)
    }

    /// The degree stands to the left of the hook, above its row.
    fn root(&self, degree: Drawn, inside: Drawn) -> Option<Drawn> {
        let [corner, upright, hook] = self
            .charset
            .pick(["  ", " |", "\\/"], ["┌", "│", "√"])
            .map(|row| row.chars().collect::<Vec<char>>());
        let uprights = iter::repeat_n(upright, inside.height().saturating_sub(1));
        let mut sign = Drawn::line(hook.clone());
        sign.rows = iter::once(corner).chain(uprights).chain([hook]).collect();
        let line = self.line(vec![self.charset.pick('_', '─'); inside.width])?;
        let height = sign.height().max(degree.height() + 1);
        let top = height - sign.height();
        let left = degree.width + usize::from(degree.is_open) * PIECEWISE_GAP;
        let right = left + sign.width;
        let (width, baseline) = (right + inside.width, top + 1 + inside.baseline);
        let is_open = inside.is_open;
        let parts = vec![
            (0, height - 1 - degree.height(), degree),
            (left, top, sign),
            (right, top, line),
            (right, top + 1, inside),
        ];
        let mut root = self.place(width, height, baseline, parts)?;
        root.is_open = is_open;
        Some(root)
    }

    /// A blank row parts the rows. The baseline is the one in the middle, so
    /// that a sign after a piecewise value stands beside no condition; a table
    /// with an odd number of rows has that of its middle row.
    fn table(&self, cells: Vec<Drawn>, columns: usize) -> Option<Drawn> {
        let (mut drawn, rows) = self.stack(cells, columns, 1)?;
        let (top, baseline) = *rows.get(rows.len() / 2)?;
        drawn.baseline = match rows.len() % 2 {
            0 => top - 1,
            _ => baseline,
        };
        Some(drawn)
    }

    /// A blank row parts the conditions when one of them is taller than one
    /// character.
    fn conditions(&self, conditions: Vec<Drawn>) -> Option<Drawn> {
        let is_tall = conditions.iter().any(|condition| condition.height() > 1);
        let (drawn, _) = self.stack(conditions, 1, usize::from(is_tall))?;
        Some(drawn)
    }

    /// `cells` in rows of `columns` with `blank` rows between two of them, each
    /// cell at the left of its column and on the baseline of its row, and the
    /// top and the baseline of each row. The baseline of the whole is that of
    /// the first row, and it is open when the last cell of any row is.
    fn stack(
        &self,
        cells: Vec<Drawn>,
        columns: usize,
        blank: usize,
    ) -> Option<(Drawn, Vec<(usize, usize)>)> {
        let gaps = COLUMN_GAP * (columns - 1);
        let is_last_open = |row: &[Drawn]| row.last().is_some_and(|cell| cell.is_open);
        let is_open = cells.chunks(columns).any(is_last_open);
        let mut widths = vec![0; columns];
        for row in cells.chunks(columns) {
            for (k, (width, cell)) in widths.iter_mut().zip(row).enumerate() {
                // Nothing stands beside the last column.
                let is_beside = usize::from(cell.is_open && k + 1 < columns);
                let more = is_beside * (PIECEWISE_GAP - COLUMN_GAP);
                *width = (cell.width + more).max(*width);
            }
        }
        let mut placed: Vec<Placed> = Vec::new();
        let mut rows = Vec::new();
        let mut height = 0;
        let mut cells = cells.into_iter();
        while cells.len() > 0 {
            let row: Vec<Drawn> = cells.by_ref().take(columns).collect();
            let above = row.iter().map(|cell| cell.baseline).max().unwrap_or(0);
            let below = row.iter().map(Drawn::below).max().unwrap_or(0);
            let top = if rows.is_empty() { 0 } else { height + blank };
            let baseline = top + above;
            rows.push((top, baseline));
            let mut left = 0;
            for (cell, width) in row.into_iter().zip(&widths) {
                placed.push((left, baseline - cell.baseline, cell));
                left += width + COLUMN_GAP;
            }
            height = baseline + 1 + below;
        }
        // A list can be empty, and a table never is.
        let first = rows.first().map_or(0, |&(_, baseline)| baseline);
        let width = widths.iter().sum::<usize>() + gaps;
        let mut stack = self.place(width, height, first, placed)?;
        stack.is_open = is_open;
        Some((stack, rows))
    }

    /// The marked part above a row of `^` as long as it is.
    fn marked(&self, part: Drawn) -> Option<Drawn> {
        let (width, height, baseline) = (part.width, part.height(), part.baseline);
        let (before, after, is_open) = (part.before, part.after, part.is_open);
        let mark = Drawn::line(vec!['^'; width]);
        let height_with_mark = height + mark.height();
        let parts = vec![(0, 0, part), (0, height, mark)];
        let mut drawn = self.place(width, height_with_mark, baseline, parts)?;
        (drawn.before, drawn.after, drawn.is_open) = (before, after, is_open);
        Some(drawn)
    }

    /// `parts` at their places in `width` columns and `height` rows.
    fn place(
        &self,
        width: usize,
        height: usize,
        baseline: usize,
        parts: Vec<Placed>,
    ) -> Option<Drawn> {
        if width > self.columns || height > self.rows {
            return None;
        }
        let mut rows = vec![vec![' '; width]; height];
        for (left, top, part) in parts {
            for (row, from) in rows.iter_mut().skip(top).zip(part.rows) {
                for (cell, c) in row.iter_mut().skip(left).zip(from) {
                    *cell = c;
                }
            }
        }
        Some(Drawn {
            rows,
            width,
            baseline,
            ..Drawn::nothing()
        })
    }
}

/// How many rows `node` takes at least, as far as its kind tells it: one for
/// each condition of a list, and one for each row of a table and for each blank
/// row between them.
fn fewest_rows(node: &Node) -> usize {
    match node.kind() {
        NodeKind::ConditionList(conditions) => conditions.len(),
        NodeKind::Table(table) => 2 * table.rows() - 1,
        _ => 0,
    }
}

/// Whether `node` is the right bracket or bar of a pair.
fn is_closing(node: &Node) -> bool {
    matches!(node.kind(), NodeKind::Operator(sign) if sign.is_stretchy() && sign.form() == Form::Postfix)
}

/// Whether `node` is the brace before the table of a piecewise value.
fn is_brace(node: &Node) -> bool {
    matches!(node.kind(), NodeKind::Operator(sign) if sign.is_stretchy() && sign.symbol() == Symbol::LeftBrace)
}

/// The children, when there are `N` of them.
fn exactly<const N: usize>(children: Vec<Drawn>) -> Option<[Drawn; N]> {
    children.try_into().ok()
}

#[cfg(test)]
mod tests;
