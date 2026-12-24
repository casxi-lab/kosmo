//! The one-line formula editing control and the messages of its editing
//! operations.

use std::fmt;

use kosmo_controls::State;
use kosmo_math_model::{Completeness, EditBuffer, Hole, HoleKind, Item, Rejected};
use kosmo_platform::accesskit::{self, Role};
use kosmo_render::{Cap, Command, Glyph, Join, Path};
use kosmo_types::{Fx, Point, Rect, Size, round};
use kosmo_ui::{
    App, ColorToken, Context, Control, DELETE_BACKWARD, DrawContext, Font, FontSize, Handling,
    INSERT_TEXT, Kind, LaidText, MOVE_LEFT, MOVE_RIGHT, Node, Phase, Space, TOKENS, Text,
};

/// An editing operation of one line, the message that the formula editing
/// control outputs for a command.
///
/// Each operation is one method of `EditBuffer`, which
/// [`Edit::apply`] calls: the application applies the operation to the
/// line in its model when `update` handles the message.
///
/// ```
/// use kosmo_math_controls::Edit;
/// use kosmo_math_model::EditBuffer;
///
/// let mut line = EditBuffer::new();
/// Edit::InsertChar('1').apply(&mut line)?;
/// Edit::InsertChar('2').apply(&mut line)?;
/// Edit::MoveLeft.apply(&mut line)?;
/// Edit::DeleteBackward.apply(&mut line)?;
/// assert_eq!(line.items().len(), 1);
/// assert_eq!(line.cursor().index, 0);
/// assert!(Edit::InsertChar(';').apply(&mut line).is_err());
/// # Ok::<(), kosmo_math_model::Rejected>(())
/// ```
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Edit {
    /// Inserts the character at the cursor: `EditBuffer::insert_char`.
    InsertChar(char),
    /// Deletes the selection or the item before the cursor:
    /// `EditBuffer::delete_backward`.
    DeleteBackward,
    /// Moves the cursor one item to the left: `EditBuffer::move_left`.
    MoveLeft,
    /// Moves the cursor one item to the right: `EditBuffer::move_right`.
    MoveRight,
}

impl Edit {
    /// The operation of `command`, for the commands that the minimal key map
    /// gives the formula editing control: `MOVE_LEFT`, `MOVE_RIGHT`,
    /// `DELETE_BACKWARD` and `INSERT_TEXT` with its character. Any other
    /// command, and `INSERT_TEXT` without a character, has none.
    pub fn of(command: &kosmo_ui::Command) -> Option<Edit> {
        match command.id {
            MOVE_LEFT => Some(Edit::MoveLeft),
            MOVE_RIGHT => Some(Edit::MoveRight),
            DELETE_BACKWARD => Some(Edit::DeleteBackward),
            INSERT_TEXT => command.text.map(Edit::InsertChar),
            _ => None,
        }
    }

    /// Applies the operation to `line` by calling the one method of
    /// `EditBuffer` that it names. A rejected edit changes nothing, as
    /// `EditBuffer` states; moving the cursor cannot fail.
    pub fn apply(self, line: &mut EditBuffer) -> Result<(), Rejected> {
        match self {
            Edit::InsertChar(c) => line.insert_char(c),
            Edit::DeleteBackward => line.delete_backward(),
            Edit::MoveLeft => {
                line.move_left();
                Ok(())
            }
            Edit::MoveRight => {
                line.move_right();
                Ok(())
            }
        }
    }
}

/// The character that holds the place of a hole, of an item without a
/// character and of the end of the line in the laid-out text: U+25A1,
/// which Fira Mono has. The control draws its own marks there and never
/// the character's glyph.
const PLACE: char = '\u{25a1}';

/// The character of the accessibility value for an item without a
/// character of its own.
const NO_CHARACTER: char = '\u{fffd}';

/// What the control draws in a cell of the laid-out text: one character of
/// Fira Mono, which every cell is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Mark {
    /// A character of the line, drawn as its glyph in `ColorToken::Text`.
    Char,
    /// A missing operand, argument or comparison, an empty line or an item
    /// without a character, drawn as the outline of a rectangle in
    /// `ColorToken::TextSecondary`.
    Box,
    /// A missing operator, drawn as a thin vertical line in
    /// `ColorToken::TextSecondary`.
    Bar,
    /// A missing right bracket, drawn as the glyph of `)` in
    /// `ColorToken::TextSecondary`.
    Bracket,
    /// The end of the line, which takes the place of the cursor there and
    /// draws nothing.
    End,
}

/// A cell of the laid-out text: the place in the line before which it
/// stands, from 0 to the number of items, and what it draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Cell {
    at: usize,
    mark: Mark,
}

/// The one-line formula editing control: the items, the holes and the
/// cursor of a line that the application's model holds, as a text leaf in
/// Fira Mono at `FontSize::Body`, and the messages of the editing
/// operations that the commands of key presses give.
///
/// The control keeps no editing structure: its value is what the view
/// takes from the model's `EditBuffer` when it builds the control, and an
/// edit reaches the line only as a message. When the control is the
/// focused control, it handles in the target phase the commands
/// `MOVE_LEFT`, `MOVE_RIGHT`, `DELETE_BACKWARD` and `INSERT_TEXT` with
/// its character, which the minimal key map gives the keys `Left`,
/// `Right`, `Delete` and a character: for each it outputs the [`Edit`]
/// given to the function `message`, which turns it into a message of the
/// application. It has no binding table of its own and handles no other
/// command, so `EVALUATE_SELECTION` and `CANCEL_JOB` go on to its
/// ancestors and the application. It keeps nothing in its presentation
/// state, `kosmo_controls::State`, which it shares with the basic
/// controls so that one control enum of an application holds both.
///
/// The laid-out text has one cell for each item, one for each hole, in
/// front of the item before which the hole lies, and one for the end of
/// the line; every cell is one character of Fira Mono, whose characters
/// all have one advance. A character draws as its glyph in
/// `ColorToken::Text`. A missing operand, argument or comparison and an
/// empty line draw as the outline of a rectangle, a missing operator as a
/// thin vertical line and a missing right bracket as the glyph of `)`, all in
/// `ColorToken::TextSecondary`. An item without a character, which the
/// first release cannot build, draws as a missing operand does. The
/// cursor is a filled rectangle in `ColorToken::Accent`, as wide as
/// `Space::Xs` in `TOKENS` and as high as the line, centred on the left
/// edge of the first cell at its place, so in front of the holes there,
/// and it does not blink. A selection of the line is not drawn. The places
/// of the marks and of the cursor come from the origins of the glyphs that
/// the layout pass gives the text.
///
/// Its accessibility node is a `Role::TextInput` named by its name, whose
/// value is the text of the line with U+25A1 for each hole and U+FFFD for
/// an item without a character.
///
/// ```
/// use kosmo_math_controls::{Edit, Formula};
/// use kosmo_math_model::EditBuffer;
///
/// let mut line = EditBuffer::new();
/// line.insert_text("1/")?;
/// let control = Formula::new("Input", &line, |edit: Edit| edit);
/// assert_eq!(control.name(), "Input");
/// assert_eq!(control.value(), "1/\u{25a1}");
/// # Ok::<(), kosmo_math_model::Rejected>(())
/// ```
pub struct Formula<M> {
    name: String,
    /// The laid-out text, one character for each cell.
    text: String,
    cells: Vec<Cell>,
    /// The index of the cell at whose left edge the cursor stands.
    cursor: usize,
    value: String,
    message: fn(Edit) -> M,
}

impl<M> Formula<M> {
    /// The control named `name` over `line`, whose edits `message` turns
    /// into messages of the application.
    pub fn new(name: impl Into<String>, line: &EditBuffer, message: fn(Edit) -> M) -> Formula<M> {
        let items = line.items();
        let mut holes = match line.completeness() {
            Completeness::Incomplete(holes) => holes,
            Completeness::Complete | Completeness::Invalid(_) => Vec::new(),
        };
        // Holes come in reading order; a stable sort by place keeps that
        // order among the holes of one place.
        holes.sort_by_key(|hole| hole.position.index);
        let mut holes = holes.iter().peekable();
        let mut cells = Vec::with_capacity(items.len() + holes.len() + 1);
        let mut text = String::new();
        let mut value = String::new();
        for at in 0..=items.len() {
            while let Some(hole) = holes.next_if(|hole| hole.position.index <= at) {
                let (mark, shown) = hole_mark(hole);
                cells.push(Cell { at, mark });
                text.push(shown);
                value.push(PLACE);
            }
            match items.get(at) {
                Some(Item::Char(c)) => {
                    cells.push(Cell {
                        at,
                        mark: Mark::Char,
                    });
                    text.push(*c);
                    value.push(*c);
                }
                // An item without a character: a template, which the first
                // release cannot build.
                Some(_) => {
                    cells.push(Cell {
                        at,
                        mark: Mark::Box,
                    });
                    text.push(PLACE);
                    value.push(NO_CHARACTER);
                }
                None => {
                    cells.push(Cell {
                        at,
                        mark: Mark::End,
                    });
                    text.push(PLACE);
                }
            }
        }
        let place = line.cursor().index.min(items.len());
        let cursor = cells
            .iter()
            .position(|cell| cell.at == place)
            .unwrap_or(cells.len().saturating_sub(1));
        Formula {
            name: name.into(),
            text,
            cells,
            cursor,
            value,
            message,
        }
    }

    /// The control's name, the name of its accessibility node.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The value of its accessibility node: the text of the line with
    /// U+25A1 for each hole and U+FFFD for an item without a character.
    pub fn value(&self) -> &str {
        &self.value
    }
}

/// The mark of `hole` and the character that holds its place.
fn hole_mark(hole: &Hole) -> (Mark, char) {
    match hole.kind {
        HoleKind::MissingOperator => (Mark::Bar, PLACE),
        HoleKind::MissingRightBracket => (Mark::Bracket, ')'),
        // An empty line, a missing operand, argument or comparison, and a
        // kind that a later release adds.
        _ => (Mark::Box, PLACE),
    }
}

impl<M> Clone for Formula<M> {
    fn clone(&self) -> Formula<M> {
        Formula {
            name: self.name.clone(),
            text: self.text.clone(),
            cells: self.cells.clone(),
            cursor: self.cursor,
            value: self.value.clone(),
            message: self.message,
        }
    }
}

impl<M> fmt::Debug for Formula<M> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Formula")
            .field("name", &self.name)
            .field("text", &self.text)
            .field("cursor", &self.cursor)
            .field("value", &self.value)
            .finish_non_exhaustive()
    }
}

impl<A: App> Control<A> for Formula<A::Message> {
    type State = State;

    fn kind(&self) -> Kind {
        Kind::new("formula")
    }

    fn handle(
        &self,
        phase: Phase,
        command: &kosmo_ui::Command,
        cx: &mut Context<'_, A, State>,
    ) -> Handling {
        if phase != Phase::Target {
            return Handling::Unhandled;
        }
        let Some(edit) = Edit::of(command) else {
            return Handling::Unhandled;
        };
        cx.message((self.message)(edit));
        Handling::Handled
    }

    fn layout(&self, _: &State) -> Node<'_> {
        Node::Text(Text::new(&self.text, Font::Mono, FontSize::Body))
    }

    fn accessibility(&self, _: &State, node: &mut accesskit::Node) {
        node.set_role(Role::TextInput);
        node.set_label(self.name.as_str());
        node.set_value(self.value.as_str());
    }

    fn draw(&self, cx: &mut DrawContext<'_, State>) {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-math-controls::formula");
        let Some(text) = cx.text() else {
            return;
        };
        let [ink, secondary, accent] = [
            ColorToken::Text,
            ColorToken::TextSecondary,
            ColorToken::Accent,
        ]
        .map(|token| cx.color(token));
        // The run starts at the box's origin, which moves no glyph, so its
        // positions stay those that the layout pass gave the paragraph.
        let Ok(Command::Glyphs {
            font, size, glyphs, ..
        }) = text.paragraph.run(Point::default(), ink)
        else {
            return;
        };
        let run = |marks: &[Mark], color| {
            let chosen: Vec<Glyph> = glyphs
                .iter()
                .zip(&self.cells)
                .filter(|(_, cell)| marks.contains(&cell.mark))
                .map(|(glyph, _)| *glyph)
                .collect();
            (!chosen.is_empty()).then_some(Command::Glyphs {
                font,
                size,
                color,
                glyphs: chosen,
            })
        };
        if glyphs.len() != self.cells.len() {
            // Not reached: every cell is one character of Fira Mono, which
            // shapes each character of a line and U+25A1 into one glyph.
            // Text that shaped otherwise is drawn without marks or cursor,
            // its glyphs paired with the cells in order, so glyphs beyond
            // the cells or paired with the end of the line are left out,
            // and the placeholder of a hole is drawn as its glyph.
            let all = [Mark::Char, Mark::Box, Mark::Bar, Mark::Bracket];
            if let Some(run) = run(&all, ink) {
                cx.draw(run);
            }
            return;
        }
        let mut commands: Vec<Command> =
            [run(&[Mark::Char], ink), run(&[Mark::Bracket], secondary)]
                .into_iter()
                .flatten()
                .collect();
        let cells = Cells::new(text, &glyphs);
        for (index, cell) in self.cells.iter().enumerate() {
            let shape = match cell.mark {
                Mark::Box => cells.outline(index).map(|path| Command::StrokePath {
                    path,
                    width: px(1),
                    join: Join::Miter,
                    cap: Cap::Butt,
                    color: secondary,
                }),
                Mark::Bar => cells.bar(index).map(|rect| Command::FillRect {
                    rect,
                    color: secondary,
                }),
                Mark::Char | Mark::Bracket | Mark::End => None,
            };
            commands.extend(shape);
        }
        if let Some(rect) = cells.cursor(self.cursor) {
            commands.push(Command::FillRect {
                rect,
                color: accent,
            });
        }
        for command in commands {
            cx.draw(command);
        }
    }
}

/// `pixels` whole pixels.
const fn px(pixels: i32) -> Fx {
    Fx::from_units(pixels * 64)
}

/// The rectangle from (`left`, `top`) of `width` × `height` whole pixels,
/// or `None` when it does not fit or has no area.
fn rect_px(left: i32, top: i32, width: i32, height: i32) -> Option<Rect> {
    if width <= 0 || height <= 0 {
        return None;
    }
    let origin = Point::new(Fx::from_pixels(left)?, Fx::from_pixels(top)?);
    let size = Size::new(Fx::from_pixels(width)?, Fx::from_pixels(height)?)?;
    Some(Rect::new(origin, size))
}

/// The geometry of the cells of the laid-out text, in whole pixels of the
/// control's box: one glyph for each cell, in the order of the cells,
/// which is the visual order of the text of one direction.
struct Cells {
    /// For each cell: its left edge, its right edge and the index of its
    /// line, in 1/64 pixel.
    edges: Vec<(Fx, Fx, usize)>,
    /// For each line: its baseline, its top and its bottom.
    lines: Vec<(Fx, Fx, Fx)>,
    /// The font size, in whole pixels.
    em: i32,
}

impl Cells {
    /// The cells of the laid-out `text`, whose glyphs, every line's in
    /// turn, are `glyphs`.
    fn new(text: &LaidText, glyphs: &[Glyph]) -> Cells {
        let paragraph = &text.paragraph;
        let laid = paragraph.lines();
        let ascent = laid.first().map_or(Fx::ZERO, |line| line.baseline());
        let count = i32::try_from(laid.len()).unwrap_or(i32::MAX).max(1);
        let height = Fx::from_units(paragraph.height().units() / count);
        let mut lines = Vec::with_capacity(laid.len());
        let mut line_of = Vec::with_capacity(glyphs.len());
        for (index, line) in laid.iter().enumerate() {
            let top = line.baseline().checked_sub(ascent).unwrap_or(Fx::ZERO);
            let bottom = top.checked_add(height).unwrap_or(top);
            lines.push((line.baseline(), top, bottom));
            line_of.extend(line.glyphs().iter().map(|_| index));
        }
        // Every character of Fira Mono has one advance: the distance of two
        // glyphs on one line, or the width of a paragraph of one glyph per
        // line.
        let advance = glyphs
            .windows(2)
            .zip(line_of.windows(2))
            .find(|(_, line)| line[0] == line[1])
            .and_then(|(pair, _)| pair[1].origin.x.checked_sub(pair[0].origin.x))
            .unwrap_or_else(|| paragraph.width());
        let edges = glyphs
            .iter()
            .enumerate()
            .map(|(index, glyph)| {
                let line = line_of.get(index).copied().unwrap_or(0);
                let left = glyph.origin.x;
                let right = match (glyphs.get(index + 1), line_of.get(index + 1)) {
                    (Some(next), Some(&next_line)) if next_line == line => next.origin.x,
                    _ => left.checked_add(advance).unwrap_or(left),
                };
                (left, right, line)
            })
            .collect();
        Cells {
            edges,
            lines,
            em: round(paragraph.style().size()),
        }
    }

    /// The left and right edges of cell `index` and its line's baseline,
    /// top and bottom.
    fn cell(&self, index: usize) -> Option<(Fx, Fx, (Fx, Fx, Fx))> {
        let &(left, right, line) = self.edges.get(index)?;
        Some((left, right, *self.lines.get(line)?))
    }

    /// The top and height of the marks of holes on the line of baseline
    /// `baseline`: from 9/16 of the font size above the baseline to it.
    fn mark_rows(&self, baseline: Fx) -> (i32, i32) {
        let height = self.em * 9 / 16;
        (round(baseline) - height, height)
    }

    /// The outline of a rectangle in cell `index`: one pixel in from the
    /// cell's left edge, two pixels narrower than its advance, and as high
    /// as the marks of holes, as a closed path through the centres of its
    /// edge pixels, for a stroke one pixel wide.
    fn outline(&self, index: usize) -> Option<Path> {
        let (left, right, (baseline, _, _)) = self.cell(index)?;
        let x = round(left) + 1;
        let width = round(right.checked_sub(left)?) - 2;
        let (top, height) = self.mark_rows(baseline);
        if width <= 1 || height <= 1 {
            return None;
        }
        let at = |x: i32, y: i32| -> Option<Point> {
            let half = Fx::from_units(32);
            Some(Point::new(
                Fx::from_pixels(x)?.checked_add(half)?,
                Fx::from_pixels(y)?.checked_add(half)?,
            ))
        };
        let (x1, y1) = (x + width - 1, top + height - 1);
        let mut path = Path::new(at(x, top)?);
        path.line_to(at(x1, top)?)
            .line_to(at(x1, y1)?)
            .line_to(at(x, y1)?)
            .close();
        Some(path)
    }

    /// A vertical line one pixel wide at the centre of cell `index`, as
    /// high as the marks of holes.
    fn bar(&self, index: usize) -> Option<Rect> {
        let (left, right, (baseline, _, _)) = self.cell(index)?;
        let centre = Fx::from_units(left.units().checked_add(right.units())? / 2);
        let (top, height) = self.mark_rows(baseline);
        rect_px(round(centre), top, 1, height)
    }

    /// The cursor at the left edge of cell `index`: as wide as `Space::Xs`
    /// and as high as the cell's line, centred on the edge and kept inside
    /// the box at its left.
    fn cursor(&self, index: usize) -> Option<Rect> {
        let (left, _, (_, top, bottom)) = self.cell(index)?;
        let width = round(TOKENS.space(Space::Xs));
        let x = (round(left) - width / 2).max(0);
        let (top, bottom) = (round(top), round(bottom));
        rect_px(x, top, width, bottom - top)
    }
}
