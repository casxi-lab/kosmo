//! What the formula editing control shows in two dimensions: the formula with
//! its holes, the selection behind it and the cursor in front of it, moved so
//! that the cursor is in the box. A formula beyond a bound is one line of text
//! around the cursor instead, with the same marks.

use core::ops::Range;

use kosmo_controls::State;
use kosmo_math_layout::{Ink, MathBoxes};
use kosmo_math_model::presentation::PresentationTree;
use kosmo_math_model::{Fragment, HoleKind, LinearText, PartKind, Place, Position};
use kosmo_render::{Command, Glyph};
use kosmo_text::{MONO, Paragraph, TextStyle};
use kosmo_types::{Fx, Point, Rect, Size, round};
use kosmo_ui::{
    ColorToken, DrawContext, FontSize, Measure, MeasureContext, Measured, SizeToken, Space, TOKENS,
};

use crate::math_view::{Drawing, Overhang, typeset_line};

/// The most nodes of the presentation tree of a formula that the formula
/// editing control sets in two dimensions. It shows a longer one as a line of
/// text.
///
/// This bound, [`MAX_INPUT_COMMANDS`] and [`MAX_INPUT_ITEMS`] leave room in a
/// display list for the rest of a window: a display list that is too long is
/// refused, and the window would not be drawn at all.
pub const MAX_INPUT_NODES: usize = 8_192;

/// The most commands of a display list that the formula editing control draws,
/// its cursor and its selection included; a formula that would draw more is
/// shown as a line of text, which never does. A formula on the input line has a
/// command for some of its nodes and one for each font, size and ink. Only a root
/// can have two, and one with two has a row in it, which has none, so
/// [`MAX_INPUT_NODES`] keeps the formula below this bound.
pub const MAX_INPUT_COMMANDS: usize = MAX_INPUT_NODES + 64;

/// The most commands besides the formula or the line of text: the selection,
/// the cursor, and the two of the group that moves everything.
const MARKS: usize = 4;

/// The most items of a display list, glyphs and elements of paths, that the
/// formula editing control draws for a formula; one that would draw more is
/// shown as a line of text, which has no more either.
pub const MAX_INPUT_ITEMS: usize = 20_480;

/// The most cells of the line of text that takes the place of a formula. A
/// surface shows fewer than a quarter of them.
const WINDOW: usize = 4_096;

/// What a cell of a line of text shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cell {
    /// A character of the linear text.
    Char,
    /// The frame of a missing operand, argument or comparison, an empty slot
    /// or an empty line.
    Frame,
    /// The bar of a missing operator.
    Bar,
    /// A missing right bracket.
    Bracket,
}

/// The character that keeps the place of a frame or a bar: U+25A1, which Fira
/// Mono has. Its glyph is never drawn.
const PLACE: char = '\u{25a1}';

/// What the leaf is measured from. The cursor and the selection are not part
/// of it, so moving the cursor lays nothing out again, unless the line of text
/// starts somewhere else then.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Content {
    /// The formula with the part marked that an error is about.
    marked: Option<PresentationTree>,
    /// `None` for a formula that nests too deep for a tree.
    tree: Option<PresentationTree>,
    /// The cells of the line of text, each with its character.
    cells: Vec<(Cell, char)>,
}

/// The cursor and the selection of a formula and of its line of text, and the
/// error in the latter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Marks {
    cursor: Position,
    selection: Option<Fragment>,
    /// The number of the cell at whose left edge the cursor is.
    cell: usize,
    /// The cells that are selected.
    cells: Range<usize>,
    /// The cells that show what an error is about.
    wrong: Range<usize>,
}

impl Content {
    /// The formula `tree`, whose linear text is `written`, and its marks, with
    /// what `error` is about marked.
    pub(super) fn new(
        tree: Option<PresentationTree>,
        written: &LinearText,
        cursor: Position,
        selection: Option<Fragment>,
        error: Option<Place>,
    ) -> (Content, Marks) {
        let mut cells = Vec::with_capacity(written.text().len());
        let mut starts = Vec::with_capacity(written.text().len());
        for part in written.parts() {
            let text = written.text().get(part.bytes.clone()).unwrap_or_default();
            for (at, c) in text.char_indices() {
                starts.push(part.bytes.start + at);
                cells.push(match part.kind {
                    PartKind::Hole(HoleKind::MissingOperator) => (Cell::Bar, PLACE),
                    PartKind::Hole(HoleKind::MissingRightBracket) => (Cell::Bracket, ')'),
                    PartKind::Hole(_) => (Cell::Frame, PLACE),
                    _ => (Cell::Char, c),
                });
            }
        }
        let cell_at = |position: Position| {
            let byte = written.offset(position).unwrap_or(written.text().len());
            starts.partition_point(|&start| start < byte)
        };
        let cell = cell_at(cursor);
        let selected = selection.map_or(cell..cell, |fragment| {
            let at = |index| {
                cell_at(Position {
                    block: fragment.block(),
                    index,
                })
            };
            at(fragment.start())..at(fragment.end())
        });
        let wrong = error.map_or(cell..cell, |place| cells_of(written, place));
        let window = window(cell, cells.len());
        let inside = |cell: usize| cell.clamp(window.start, window.end) - window.start;
        let marks = Marks {
            cursor,
            selection,
            cell: inside(cell),
            cells: inside(selected.start)..inside(selected.end),
            wrong: inside(wrong.start)..inside(wrong.end),
        };
        let cells = cells.get(window).unwrap_or_default().to_vec();
        let marked = error.and_then(|place| tree.as_ref()?.marked(place));
        let content = Content {
            marked,
            tree,
            cells,
        };
        (content, marks)
    }

    /// The formula `tree` in two dimensions, or `None` when it is beyond a bound.
    fn formula(
        tree: &PresentationTree,
        size: FontSize,
        cx: &mut MeasureContext<'_>,
    ) -> Option<Laid> {
        if tree.root().count() > MAX_INPUT_NODES {
            return None;
        }
        let previous = cx.previous::<Content>().and_then(|(_, laid)| laid.as_ref());
        let previous = previous.and_then(|laid| match &laid.shown {
            Shown::Formula { boxes, .. } => Some(&**boxes),
            Shown::Line { .. } => None,
        });
        let boxes = typeset_line(tree, size, previous, cx)?;
        let overhang = Overhang::of(&boxes, cx);
        let below = boxes.size().height().checked_sub(boxes.baseline())?;
        let line = LineBox::new(cx.font_size(size), boxes.baseline(), below)?;
        let (before, after) = beside_the_cursor()?;
        let left = overhang.left.max(before);
        let top = line.baseline.checked_sub(boxes.baseline())?;
        let mut drawing = Drawing::default();
        drawing.add(&boxes, Point::new(left, top), MAX_INPUT_ITEMS, cx)?;
        if drawing.commands() + MARKS > MAX_INPUT_COMMANDS {
            return None;
        }
        let width = boxes.size().width().checked_add(left)?;
        let width = width.checked_add(overhang.right.max(after))?;
        Some(Laid {
            size: Size::new(width, line.height)?,
            baseline: line.baseline,
            origin: Point::new(left, top),
            shown: Shown::Formula {
                boxes: Box::new(boxes),
                drawing,
            },
        })
    }

    /// The line of text.
    fn line(&self, size: FontSize, cx: &mut MeasureContext<'_>) -> Option<Laid> {
        let em = cx.font_size(size);
        let text: String = self.cells.iter().map(|&(_, c)| c).collect();
        let style = TextStyle::new(MONO, em).ok()?;
        let line = cx.fonts().layout(&text, style, None).ok()?;
        let baseline = line.lines().first()?.baseline();
        let below = line.height().checked_sub(baseline)?;
        let room = LineBox::new(em, baseline, below)?;
        let (left, after) = beside_the_cursor()?;
        let width = line.width().checked_add(left)?.checked_add(after)?;
        Some(Laid {
            size: Size::new(width, room.height)?,
            baseline: room.baseline,
            origin: Point::new(left, room.baseline.checked_sub(baseline)?),
            shown: Shown::Line {
                line,
                cells: self.cells.iter().map(|&(cell, _)| cell).collect(),
            },
        })
    }
}

/// The cells of the linear text `written` that `place` is about. Each character
/// has one.
fn cells_of(written: &LinearText, place: Place) -> Range<usize> {
    let all = 0..written.text().chars().count();
    let mut cells = written.characters(place).unwrap_or(all.clone());
    let mut end = 0;
    let parts = written.parts().iter().map(|part| {
        let text = written.text().get(part.bytes.clone()).unwrap_or_default();
        let start = end;
        end += text.chars().count();
        (part.items, start..end)
    });
    if cells.is_empty() {
        // A position marks the part after it, or before it at the end.
        let mut parts = parts.map(|(_, part)| part);
        let after = parts.find(|part| part.contains(&cells.start) || part.end == all.end);
        return after.unwrap_or(all);
    }
    if let Place::Fragment(fragment) = place {
        // A hole at the start of the items is before them and none of them.
        let start = (fragment.block(), fragment.start());
        for (items, part) in parts {
            if items.is_empty()
                && (items.block(), items.start()) == start
                && part.start == cells.start
            {
                cells.start = part.end;
            }
        }
    }
    cells
}

/// The cells that are laid out of a line of `length` cells with the cursor at
/// `cell`: at most [`WINDOW`]. They change where the cursor passes a multiple of
/// half of them, and a quarter of them is on each side of the cursor unless the
/// line ends before.
fn window(cell: usize, length: usize) -> Range<usize> {
    let half = WINDOW / 2;
    let start = (cell / half * half).saturating_sub(half / 2);
    let start = start.min(length.saturating_sub(WINDOW));
    start..length.min(start + WINDOW)
}

/// How much room a cursor at the left end needs before it and one at the right
/// end after it, in whole pixels.
fn beside_the_cursor() -> Option<(Fx, Fx)> {
    let width = round(TOKENS.space(Space::Xs));
    Some((
        Fx::from_pixels(width / 2)?,
        Fx::from_pixels(width - width / 2)?,
    ))
}

/// The box of a line of input, which is at least as high as a line of text, so
/// that the first characters do not move what is below.
struct LineBox {
    height: Fx,
    baseline: Fx,
}

impl LineBox {
    /// The box for what reaches `above` and `below` the baseline at the font
    /// size `em`. A line of text is 6/5 em high, as `Tokens::line_height` has
    /// it, with the em of a cursor in its middle, of which a quarter is below
    /// the baseline.
    fn new(em: Fx, above: Fx, below: Fx) -> Option<LineBox> {
        let line = em.units().checked_mul(6)?.checked_add(2)? / 5;
        let least = em.units().checked_mul(17)? / 20;
        let baseline = above.max(Fx::from_units(least));
        let height = baseline.checked_add(below.max(Fx::from_units(line - least)))?;
        Some(LineBox { height, baseline })
    }
}

/// Where a cursor goes that moves one line up or down.
pub(super) enum Vertical {
    /// To this position, aiming at a place so far to the right.
    To(Position, Fx),
    /// No line of the formula is there.
    Nowhere,
    /// The boxes are not those of the formula that has the cursor.
    Unknown,
}

/// The boxes of the leaf.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Laid {
    /// The size of the leaf, which its box can be smaller than.
    size: Size,
    baseline: Fx,
    /// Where the top left corner of the formula or of the text is.
    origin: Point,
    shown: Shown,
}

#[derive(Debug, PartialEq, Eq)]
enum Shown {
    Formula {
        boxes: Box<MathBoxes>,
        drawing: Drawing,
    },
    /// The line of text, which has one glyph for each cell.
    Line { line: Paragraph, cells: Vec<Cell> },
}

impl Measure for Content {
    type Boxes = Option<Laid>;

    fn measure(&self, size: FontSize, cx: &mut MeasureContext<'_>) -> Measured<Option<Laid>> {
        let trees = self.marked.iter().chain(&self.tree);
        let laid = trees
            .into_iter()
            .find_map(|tree| Content::formula(tree, size, cx))
            .or_else(|| self.line(size, cx));
        Measured {
            size: laid.as_ref().map_or(Size::ZERO, |laid| laid.size),
            baseline: laid.as_ref().map_or(Fx::ZERO, |laid| laid.baseline),
            boxes: laid,
        }
    }

    fn bytes(&self, laid: &Option<Laid>) -> usize {
        let shown = laid.as_ref().map_or(0, |laid| match &laid.shown {
            Shown::Formula { boxes, drawing } => boxes.bytes() + drawing.bytes(),
            Shown::Line { line, cells } => line.bytes() + size_of_val(cells.as_slice()),
        });
        size_of::<Content>()
            + size_of::<Option<Laid>>()
            + size_of_val(self.cells.as_slice())
            + shown
    }
}

impl Laid {
    /// Draws the selection, the formula and the cursor.
    pub(super) fn draw(&self, marks: &Marks, cx: &mut DrawContext<'_, State>) {
        let room = cx.size();
        let caret = self.caret(marks, cx.space(Space::Xs));
        let moved = caret.map_or(Point::default(), |caret| self.moved(caret, room));
        let is_moved = moved != Point::default();
        if is_moved {
            let Some(rect) = around(room) else {
                return;
            };
            cx.draw(Command::PushClip {
                rect,
                offset: moved,
            });
        }
        for rect in self.selected(marks) {
            cx.fill_rect(rect, ColorToken::Selection);
        }
        // `Error` has too little contrast on the selection, so the characters of
        // an error are not in it then. The line below them is.
        let error = match marks.selection {
            Some(_) => ColorToken::Text,
            None => ColorToken::Error,
        };
        match &self.shown {
            Shown::Formula { drawing, .. } => drawing.draw(ColorToken::Text, error, cx),
            Shown::Line { line, cells } => self.draw_line(line, cells, &marks.wrong, error, cx),
        }
        if let Some(caret) = caret {
            // Only the inks of the formula are on the selection.
            let ink = match marks.selection {
                Some(_) => ColorToken::Text,
                None => ColorToken::Accent,
            };
            cx.fill_rect(caret, ink);
        }
        if is_moved {
            cx.pop_clip();
        }
    }

    /// Where the cursor of `marks` goes when it moves one line up or down and
    /// aims at `goal`, or else at where it is. A line of text has no other line.
    pub(super) fn vertical(&self, marks: &Marks, goal: Option<Fx>, up: bool) -> Vertical {
        let Shown::Formula { boxes, .. } = &self.shown else {
            return Vertical::Nowhere;
        };
        let Some(caret) = caret_in(boxes, marks.cursor) else {
            return Vertical::Unknown;
        };
        let x = goal.unwrap_or(caret.origin().x);
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-math-layout::vertical");
        match boxes.vertical(marks.cursor, x, up) {
            Some(place) => Vertical::To(place, x),
            None => Vertical::Nowhere,
        }
    }

    /// The cursor, `width` wide and one em of its line high.
    fn caret(&self, marks: &Marks, width: Fx) -> Option<Rect> {
        let line = match &self.shown {
            Shown::Formula { boxes, .. } => caret_in(boxes, marks.cursor)?,
            Shown::Line { line, .. } => room_of(line, marks.cell..marks.cell)?,
        };
        let line = self.on_pixels(line)?;
        let left = line
            .origin()
            .x
            .checked_sub(Fx::from_pixels(round(width) / 2)?)?;
        let size = Size::new(width, line.size().height())?;
        Some(Rect::new(Point::new(left, line.origin().y), size))
    }

    /// The rectangles behind what is selected.
    fn selected(&self, marks: &Marks) -> Vec<Rect> {
        let Some(selection) = marks.selection else {
            return Vec::new();
        };
        let rects = match &self.shown {
            Shown::Formula { boxes, .. } => {
                #[cfg(feature = "call-probes")]
                kosmo_testkit::probe!("kosmo-math-layout::selection");
                boxes.selection(selection)
            }
            Shown::Line { line, .. } => room_of(line, marks.cells.clone()).into_iter().collect(),
        };
        rects
            .into_iter()
            .filter_map(|rect| self.on_pixels(rect))
            .collect()
    }

    /// `rect` of the formula or of the text in the coordinates of the leaf,
    /// each edge moved to the closest place that is whole pixels from the left
    /// edge or from the baseline, which are on whole pixels when the leaf is
    /// drawn.
    fn on_pixels(&self, rect: Rect) -> Option<Rect> {
        let (corner, size) = (rect.origin(), rect.size());
        let across = |x: Fx| Fx::from_pixels(round(x.checked_add(self.origin.x)?));
        let along = |y: Fx| {
            let y = y.checked_add(self.origin.y)?.checked_sub(self.baseline)?;
            Fx::from_pixels(round(y))?.checked_add(self.baseline)
        };
        let (left, top) = (across(corner.x)?, along(corner.y)?);
        let right = across(corner.x.checked_add(size.width())?)?;
        let bottom = along(corner.y.checked_add(size.height())?)?;
        let size = Size::new(right.checked_sub(left)?, bottom.checked_sub(top)?)?;
        Some(Rect::new(Point::new(left, top), size))
    }

    /// How far everything is moved in a box of the size `room`, in whole
    /// pixels: the middle of `caret` is in the middle of the box, or closer to
    /// an end when the formula ends there.
    fn moved(&self, caret: Rect, room: Size) -> Point {
        let along = |start: Fx, length: Fx, room: Fx, whole: Fx| {
            let hidden = ceiling(Fx::from_units(whole.units() - room.units()));
            let middle = start.units() + length.units() / 2;
            let start = round(Fx::from_units(middle - room.units() / 2));
            Fx::from_pixels(-start.clamp(0, hidden.max(0))).unwrap_or(Fx::ZERO)
        };
        let (corner, size) = (caret.origin(), caret.size());
        Point::new(
            along(corner.x, size.width(), room.width(), self.size.width()),
            along(corner.y, size.height(), room.height(), self.size.height()),
        )
    }

    /// Draws `line`, a glyph or a mark for each of its `cells`, those of `wrong`
    /// with a line below them and their characters in `error`.
    fn draw_line(
        &self,
        line: &Paragraph,
        cells: &[Cell],
        wrong: &Range<usize>,
        error: ColorToken,
        cx: &mut DrawContext<'_, State>,
    ) {
        let ink_of = |index, cell| match cell {
            Cell::Char if wrong.contains(&index) => Some(Ink::Error),
            Cell::Char => Some(Ink::Text),
            Cell::Bracket => Some(Ink::Secondary),
            Cell::Bar | Cell::Frame => None,
        };
        for (ink, token) in [
            (Ink::Text, ColorToken::Text),
            (Ink::Error, error),
            (Ink::Secondary, ColorToken::TextSecondary),
        ] {
            let Ok(Command::Glyphs {
                font,
                size,
                color,
                glyphs,
            }) = line.run(self.origin, cx.color(token))
            else {
                return;
            };
            let glyphs = glyphs.into_iter().zip(cells).enumerate();
            let glyphs: Vec<Glyph> = glyphs
                .filter(|&(index, (_, cell))| ink_of(index, *cell) == Some(ink))
                .map(|(_, (glyph, _))| glyph)
                .collect();
            if !glyphs.is_empty() {
                cx.draw(Command::Glyphs {
                    font,
                    size,
                    color,
                    glyphs,
                });
            }
        }
        let border = cx.size_token(SizeToken::BorderWidth);
        if !wrong.is_empty() {
            // At the lower edge of a cursor, which is below every letter.
            let room = room_of(line, wrong.clone()).and_then(|room| self.on_pixels(room));
            let below = room.and_then(|room| {
                let (corner, size) = (room.origin(), room.size());
                let bottom = corner.y.checked_add(size.height())?;
                let corner = Point::new(corner.x, bottom.checked_sub(border)?);
                Some(Rect::new(corner, Size::new(size.width(), border)?))
            });
            if let Some(below) = below {
                cx.fill_rect(below, ColorToken::Error);
            }
        }
        for (index, cell) in cells.iter().enumerate() {
            let is_bar = match cell {
                Cell::Char | Cell::Bracket => continue,
                Cell::Bar => true,
                Cell::Frame => false,
            };
            let mark = mark_in(line, index).and_then(|mark| self.on_pixels(mark));
            let Some(mark) = mark else {
                continue;
            };
            if is_bar {
                let middle = Fx::from_units(mark.size().width().units() / 2);
                let left = mark.origin().x.checked_add(middle);
                let left = left.and_then(|middle| Fx::from_pixels(round(middle)));
                let size = Size::new(border, mark.size().height());
                if let (Some(left), Some(size)) = (left, size) {
                    let bar = Rect::new(Point::new(left, mark.origin().y), size);
                    cx.fill_rect(bar, ColorToken::TextSecondary);
                }
            } else {
                cx.stroke_rect(mark, SizeToken::BorderWidth, ColorToken::TextSecondary);
            }
        }
    }
}

/// The cursor at `place` of the formula that `boxes` hold.
fn caret_in(boxes: &MathBoxes, place: Position) -> Option<Rect> {
    #[cfg(feature = "call-probes")]
    kosmo_testkit::probe!("kosmo-math-layout::caret");
    boxes.caret(place)
}

/// The left edge of the cell `index` of `line`, or the end of the line when it
/// has no more cells.
fn edge_of(line: &Paragraph, index: usize) -> Option<Fx> {
    let glyph = line.lines().first()?.glyphs().get(index);
    Some(glyph.map_or(line.width(), |glyph| glyph.origin.x))
}

/// The rectangle of the `cells` of `line`, one em high like the cursor in a
/// formula, three quarters of it above the baseline.
fn room_of(line: &Paragraph, cells: Range<usize>) -> Option<Rect> {
    let em = line.style().size();
    let baseline = line.lines().first()?.baseline();
    let above = Fx::from_units(em.units().checked_mul(3)? / 4);
    let (left, right) = (edge_of(line, cells.start)?, edge_of(line, cells.end)?);
    let corner = Point::new(left, baseline.checked_sub(above)?);
    Some(Rect::new(corner, Size::new(right.checked_sub(left)?, em)?))
}

/// The rectangle of the mark of a hole in the cell `index` of `line`: on the
/// baseline and 9/16 em high, as in a formula, and 1/18 em from the edges of
/// the cell.
fn mark_in(line: &Paragraph, index: usize) -> Option<Rect> {
    let em = line.style().size().units();
    let baseline = line.lines().first()?.baseline();
    let (side, height) = (em / 18, em.checked_mul(9)? / 16);
    let (left, right) = (edge_of(line, index)?, edge_of(line, index + 1)?);
    let width = right.units() - left.units() - 2 * side;
    let corner = Point::new(
        left.checked_add(Fx::from_units(side))?,
        baseline.checked_sub(Fx::from_units(height))?,
    );
    let size = Size::new(Fx::from_units(width), Fx::from_units(height))?;
    Some(Rect::new(corner, size))
}

/// A box of the size `room` with a pixel more on each side. The drawing pass
/// already clips a measured leaf at whole pixels of the surface, and an edge
/// between them would dim what is drawn there once more.
fn around(room: Size) -> Option<Rect> {
    let pixel = Fx::from_units(Fx::UNITS_PER_PIXEL);
    let longer = |length: Fx| length.checked_add(pixel)?.checked_add(pixel);
    let before = Fx::from_units(-Fx::UNITS_PER_PIXEL);
    let size = Size::new(longer(room.width())?, longer(room.height())?)?;
    Some(Rect::new(Point::new(before, before), size))
}

/// `length` in whole pixels, rounded up.
fn ceiling(length: Fx) -> i32 {
    let pixel = Fx::UNITS_PER_PIXEL;
    length.units().saturating_add(pixel - 1).div_euclid(pixel)
}

#[cfg(test)]
mod tests;
