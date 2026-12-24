//! Drawing a presentation tree in characters, one in each cell of a grid.
//!
//! The characters and the places of the parts are those of the section
//! "Character grid" of `docs/architecture.md`. Nothing here knows a font: a
//! grid is for a terminal, whose characters all have the same width.

use core::iter;

use super::{Identifier, Node, NodeKind, Operator, PresentationTree, Symbol, Table, visible_form};

/// The characters that a [`CharacterGrid`] is drawn with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Charset {
    /// The printable characters of ASCII. A sign that is not among them is
    /// written as it is typed, such as `<=`, and the connectives as the words
    /// `and`, `or` and `not`.
    #[default]
    Ascii,
    /// The signs of mathematical notation, and box-drawing characters for
    /// lines and tall brackets.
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
    /// In the row in the middle, the upper one of two.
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
            _ if row == last / 2 => self.middle,
            _ => self.other,
        };
        Drawn {
            rows: (0..=last).map(|row| vec![stroke(row)]).collect(),
            width: 1,
            baseline: above,
            before: false,
            // Only a table stands after a brace.
            after: self.alone == '{',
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
        let drawn = pen.node(tree.root())?;
        Some(CharacterGrid {
            rows: drawn.rows.into_iter().map(String::from_iter).collect(),
            columns: drawn.width,
            baseline: drawn.baseline,
        })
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
struct Drawn {
    rows: Vec<Vec<char>>,
    width: usize,
    /// The row that is aligned with those of the parts beside it.
    baseline: usize,
    /// Whether there is a space between it and what stands before it.
    before: bool,
    /// Whether there is a space between it and what stands after it.
    after: bool,
}

impl Drawn {
    /// One row, or nothing when there are no characters.
    fn line(row: Vec<char>) -> Drawn {
        let width = row.len();
        Drawn {
            rows: if width == 0 { Vec::new() } else { vec![row] },
            width,
            baseline: 0,
            before: false,
            after: false,
        }
    }

    const fn height(&self) -> usize {
        self.rows.len()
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

impl Pen {
    fn node(&self, node: &Node) -> Option<Drawn> {
        match node.kind() {
            NodeKind::Number(text) | NodeKind::Text(text) => self.text(text),
            NodeKind::Identifier(name) => self.name(name),
            NodeKind::Operator(operator) => self.sign(*operator),
            NodeKind::Row(nodes) => self.row(nodes),
            NodeKind::Fraction {
                numerator,
                denominator,
            } => self.fraction(numerator, denominator),
            NodeKind::SquareRoot(radicand) => self.root(radicand, None),
            NodeKind::NthRoot { radicand, degree } => self.root(radicand, Some(degree)),
            NodeKind::Superscript { base, exponent } => self.scripts(base, None, Some(exponent)),
            NodeKind::Subscript { base, subscript } => self.scripts(base, Some(subscript), None),
            NodeKind::SubSuperscript {
                base,
                subscript,
                exponent,
            } => self.scripts(base, Some(subscript), Some(exponent)),
            NodeKind::Table(table) => self.table(table),
            NodeKind::Hole(_) => self.characters(self.charset.pick("[]", "□")),
            NodeKind::Ellipsis(_) => self.characters(self.charset.pick("...", "⋯")),
            NodeKind::ConditionList(conditions) => self.stack(conditions, 1),
            NodeKind::Badge(text) => self.badge(text),
            NodeKind::ErrorMark(marked) => self.marked(marked),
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

    /// Nodes side by side, their baselines in one row.
    fn row(&self, nodes: &[Node]) -> Option<Drawn> {
        // The brackets of a pair are as tall as what is between them, so they
        // are only one row high until that is drawn.
        let mut parts = Vec::new();
        let (mut width, mut above, mut below) = (0, 0, 0);
        for node in nodes {
            let strokes = self.strokes_of(node);
            let part = match strokes {
                Some(strokes) => strokes.drawn(0, 0),
                None => self.node(node)?,
            };
            width += part.width;
            if width > self.columns {
                return None;
            }
            above = above.max(part.baseline);
            below = below.max(part.below());
            parts.push((strokes, part));
        }
        let mut placed: Vec<Placed> = Vec::new();
        let (mut left, mut before, mut after) = (0, false, false);
        for (strokes, part) in parts {
            let part = strokes.map_or(part, |strokes| strokes.drawn(above, below));
            if part.width == 0 {
                continue;
            }
            if placed.is_empty() {
                before = part.before;
            } else if after || part.before {
                left += 1;
            }
            after = part.after;
            let width = part.width;
            placed.push((left, above - part.baseline, part));
            left += width;
        }
        if placed.is_empty() {
            return Some(Drawn::line(Vec::new()));
        }
        let mut row = self.place(left, above + 1 + below, above, placed)?;
        (row.before, row.after) = (before, after);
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
    fn fraction(&self, numerator: &Node, denominator: &Node) -> Option<Drawn> {
        let over = self.node(numerator)?;
        let under = self.node(denominator)?;
        let width = over.width.max(under.width) + 2;
        let line = self.line(vec![self.charset.pick('-', '─'); width])?;
        let baseline = over.height();
        let height = baseline + 1 + under.height();
        let centered = |part: &Drawn| (width - part.width) / 2;
        let parts = vec![
            (centered(&over), 0, over),
            (0, baseline, line),
            (centered(&under), baseline + 1, under),
        ];
        self.place(width, height, baseline, parts)
    }

    /// The scripts stand to the right of the base, one wholly above it and the
    /// other wholly under it.
    fn scripts(
        &self,
        base: &Node,
        subscript: Option<&Node>,
        exponent: Option<&Node>,
    ) -> Option<Drawn> {
        let base = self.node(base)?;
        let subscript = self.optional(subscript)?;
        let exponent = self.optional(exponent)?;
        let (left, top) = (base.width, exponent.height());
        let under = top + base.height();
        let width = left + subscript.width.max(exponent.width);
        let height = under + subscript.height();
        let baseline = top + base.baseline;
        let parts = vec![
            (left, 0, exponent),
            (0, top, base),
            (left, under, subscript),
        ];
        self.place(width, height, baseline, parts)
    }

    fn optional(&self, node: Option<&Node>) -> Option<Drawn> {
        node.map_or_else(|| Some(Drawn::line(Vec::new())), |node| self.node(node))
    }

    /// The degree stands to the left of the hook, above its row.
    fn root(&self, radicand: &Node, degree: Option<&Node>) -> Option<Drawn> {
        let inside = self.node(radicand)?;
        let degree = self.optional(degree)?;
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
        let left = degree.width;
        let right = left + sign.width;
        let (width, baseline) = (right + inside.width, top + 1 + inside.baseline);
        let parts = vec![
            (0, height - 1 - degree.height(), degree),
            (left, top, sign),
            (right, top, line),
            (right, top + 1, inside),
        ];
        self.place(width, height, baseline, parts)
    }

    fn table(&self, table: &Table) -> Option<Drawn> {
        let mut drawn = self.stack(table.cells(), table.columns())?;
        drawn.baseline = drawn.height().saturating_sub(1) / 2;
        Some(drawn)
    }

    /// `nodes` in rows of `columns`, two spaces between two columns, each cell
    /// at the left of its column and on the baseline of its row. A blank row
    /// parts the rows when one of them is taller than one character. The
    /// baseline is that of the first row.
    fn stack(&self, nodes: &[Node], columns: usize) -> Option<Drawn> {
        let gaps = 2 * (columns - 1);
        if gaps > self.columns || nodes.len() / columns > self.rows {
            return None;
        }
        let mut widths = vec![0; columns];
        let mut rows = Vec::new();
        for row in nodes.chunks(columns) {
            let row: Vec<Drawn> = row
                .iter()
                .map(|cell| self.node(cell))
                .collect::<Option<_>>()?;
            for (width, cell) in widths.iter_mut().zip(&row) {
                *width = cell.width.max(*width);
            }
            rows.push(row);
        }
        let blank = usize::from(rows.iter().flatten().any(|cell| cell.height() > 1));
        let mut placed: Vec<Placed> = Vec::new();
        let (mut top, mut baseline) = (0, 0);
        for (k, row) in rows.into_iter().enumerate() {
            let above = row.iter().map(|cell| cell.baseline).max().unwrap_or(0);
            let below = row.iter().map(Drawn::below).max().unwrap_or(0);
            if k == 0 {
                baseline = above;
            } else {
                top += blank;
            }
            let mut left = 0;
            for (cell, width) in row.into_iter().zip(&widths) {
                placed.push((left, top + above - cell.baseline, cell));
                left += width + 2;
            }
            top += above + 1 + below;
        }
        self.place(widths.iter().sum::<usize>() + gaps, top, baseline, placed)
    }

    /// The marked part above a row of `^` as long as it is.
    fn marked(&self, marked: &Node) -> Option<Drawn> {
        let part = self.node(marked)?;
        let (width, height, baseline) = (part.width, part.height(), part.baseline);
        let (before, after) = (part.before, part.after);
        let mark = Drawn::line(vec!['^'; width]);
        let height_with_mark = height + mark.height();
        let parts = vec![(0, 0, part), (0, height, mark)];
        let mut drawn = self.place(width, height_with_mark, baseline, parts)?;
        (drawn.before, drawn.after) = (before, after);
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
            before: false,
            after: false,
        })
    }
}

#[cfg(test)]
mod tests;
