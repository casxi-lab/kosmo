//! The formula editing control, on one line and in two dimensions, and the
//! messages of its editing operations.

use std::fmt;

use kosmo_controls::{Goal, State};
use kosmo_math_model::presentation::PresentationTree;
use kosmo_math_model::version::SourceVersion;
use kosmo_math_model::{
    EditBuffer, HoleKind, LinearText, PartKind, Position, Rejected, Selection, Start, Writing,
    linear_text,
};
use kosmo_platform::accesskit::{self, Role};
use kosmo_render::{Cap, Command, Glyph, Join, Path};
use kosmo_types::{Fx, Point, Rect, Size, round};
use kosmo_ui::{
    App, Binding, CURSOR_LINE_BINDINGS, ColorToken, Context, Control, DELETE_BACKWARD, DrawContext,
    EXTEND_LEFT, EXTEND_RIGHT, Font, FontSize, Handling, INSERT_TEXT, Kind, LaidText, Leaf,
    MOVE_DOWN, MOVE_LEFT, MOVE_RIGHT, MOVE_TO_END, MOVE_TO_START, MOVE_UP, NEXT_HOLE, Node,
    PREVIOUS_HOLE, Phase, SELECT_ALL, Space, TOKENS, Text,
};

mod leaf;

pub use leaf::{MAX_INPUT_ITEMS, MAX_INPUT_NODES};

use leaf::{Content, Marks, Vertical};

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
    /// Types the character at the cursor as a formula in two dimensions is
    /// typed, where `/` makes a fraction and `^` a superscript:
    /// `EditBuffer::type_char`.
    TypeChar(char),
    /// Deletes the selection or the item before the cursor:
    /// `EditBuffer::delete_backward`.
    DeleteBackward,
    /// Moves the cursor one item to the left: `EditBuffer::move_left`.
    MoveLeft,
    /// Moves the cursor one item to the right: `EditBuffer::move_right`.
    MoveRight,
    /// Moves the cursor to the position, which moving up and down gives:
    /// `EditBuffer::move_to`. Without such a position nothing changes.
    MoveTo(Position),
    /// Moves the cursor to the start of the line: `EditBuffer::move_to_start`.
    MoveToStart,
    /// Moves the cursor to the end of the line: `EditBuffer::move_to_end`.
    MoveToEnd,
    /// Moves the active end of the selection to the left:
    /// `EditBuffer::extend_left`.
    ExtendLeft,
    /// Moves the active end of the selection to the right:
    /// `EditBuffer::extend_right`.
    ExtendRight,
    /// Selects the whole line: `EditBuffer::select_all`.
    SelectAll,
    /// Moves the cursor to the nearest hole before it that the line has when
    /// it is read from the start symbol: `EditBuffer::move_to_previous_hole`.
    /// Without such a hole nothing changes.
    MoveToPreviousHole(Start),
    /// Moves the cursor to the nearest hole after it, as
    /// [`MoveToPreviousHole`](Edit::MoveToPreviousHole) does to the one before
    /// it: `EditBuffer::move_to_next_hole`.
    MoveToNextHole(Start),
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

    /// The operation of `command` for a control in two dimensions that reads
    /// the line from `start`. `MOVE_UP` and `MOVE_DOWN` have none here, since
    /// where they lead is a matter of the layout.
    fn in_two_dimensions(command: &kosmo_ui::Command, start: Start) -> Option<Edit> {
        match command.id {
            INSERT_TEXT => command.text.map(Edit::TypeChar),
            MOVE_TO_START => Some(Edit::MoveToStart),
            MOVE_TO_END => Some(Edit::MoveToEnd),
            EXTEND_LEFT => Some(Edit::ExtendLeft),
            EXTEND_RIGHT => Some(Edit::ExtendRight),
            SELECT_ALL => Some(Edit::SelectAll),
            PREVIOUS_HOLE => Some(Edit::MoveToPreviousHole(start)),
            NEXT_HOLE => Some(Edit::MoveToNextHole(start)),
            _ => Edit::of(command),
        }
    }

    /// Applies the operation to `line` by calling the one method of
    /// `EditBuffer` that it names. A rejected edit changes nothing, as
    /// `EditBuffer` states; moving the cursor cannot fail.
    pub fn apply(self, line: &mut EditBuffer) -> Result<(), Rejected> {
        match self {
            Edit::InsertChar(c) => return line.insert_char(c),
            Edit::TypeChar(c) => return line.type_char(c),
            Edit::DeleteBackward => return line.delete_backward(),
            Edit::MoveLeft => line.move_left(),
            Edit::MoveRight => line.move_right(),
            Edit::MoveTo(place) => _ = line.move_to(place),
            Edit::MoveToStart => line.move_to_start(),
            Edit::MoveToEnd => line.move_to_end(),
            Edit::ExtendLeft => line.extend_left(),
            Edit::ExtendRight => line.extend_right(),
            Edit::SelectAll => line.select_all(),
            Edit::MoveToPreviousHole(start) => _ = line.move_to_previous_hole(start),
            Edit::MoveToNextHole(start) => _ = line.move_to_next_hole(start),
        }
        Ok(())
    }
}

/// The character that holds the place of a hole and of the end of the line
/// in the laid-out text: U+25A1,
/// which Fira Mono has. The control draws its own marks there and never
/// the character's glyph.
const PLACE: char = '\u{25a1}';

/// What the control draws in a cell of the laid-out text: one character of
/// Fira Mono, which every cell is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Mark {
    /// A character of the linear text of the line, drawn as its glyph in
    /// `ColorToken::Text`.
    Char,
    /// A missing operand, argument or comparison, an empty slot or an empty
    /// line, drawn as the outline of a rectangle in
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

/// The formula editing control: the items, the holes and the cursor of a line
/// that the application's model holds, and the messages of the editing
/// operations that the commands of key presses give. It shows the line as a
/// text leaf in Fira Mono at `FontSize::Body` or, when
/// [`Formula::two_dimensional`] makes it, as a formula in two dimensions.
///
/// The control keeps no editing structure: its value is what the view
/// takes from the model's `EditBuffer` when it builds the control, and an
/// edit reaches the line only as a message. When the control is the
/// focused control, it handles in the target phase the commands
/// `MOVE_LEFT`, `MOVE_RIGHT`, `DELETE_BACKWARD` and `INSERT_TEXT` with
/// its character, which the minimal key map gives the keys `Left`,
/// `Right`, `Delete` and a character: for each it outputs the [`Edit`]
/// given to the function `message`, which turns it into a message of the
/// application. In two dimensions it handles [more](Formula#keys). Any other
/// command, such as `EVALUATE_SELECTION` and `CANCEL_JOB`, goes on to its
/// ancestors and the application. Its presentation state is
/// `kosmo_controls::State`, which it shares with the basic
/// controls so that one control enum of an application holds both.
///
/// On one line the laid-out text is the linear text of the line, which
/// [`linear_text`] writes: it has one cell for each character, one for each
/// hole, in front of the item before which the hole lies, and one for the end
/// of the line; every cell is one character of Fira Mono, whose characters
/// all have one advance. A two-dimensional template is written as the
/// characters that it stands for. A character draws as its glyph in
/// `ColorToken::Text`. A missing operand, argument or comparison and an
/// empty line draw as the outline of a rectangle, a missing operator as a
/// thin vertical line and a missing right bracket as the glyph of `)`, all in
/// `ColorToken::TextSecondary`. The
/// cursor is a filled rectangle in `ColorToken::Accent`, as wide as
/// `Space::Xs` in `TOKENS` and as high as the line, centred on the left
/// edge of the first cell at its place, so in front of the holes there,
/// and it does not blink. A selection of the line is not drawn. The places
/// of the marks and of the cursor come from the origins of the glyphs that
/// the layout pass gives the text.
///
/// # In two dimensions
///
/// The control sets the formula as the [read-only formula
/// control](crate::MathView) does: a template in two dimensions, any other
/// item as it was typed, and the mark of each hole in
/// `ColorToken::TextSecondary`.
///
/// - The cursor is one em high in the font size of the place where it stands,
///   so it is lower in an exponent. It is drawn in `ColorToken::Accent`.
/// - The selection is a rectangle in `ColorToken::Selection` behind the
///   formula. The cursor is at the end of it that moves, in
///   `ColorToken::Text`, which can be told from the selection.
/// - The box is at least as high as a line of text, so the first characters
///   move nothing that is below.
/// - In a box that is smaller than the formula everything is moved by whole
///   pixels, so that the cursor is in the middle of the box, or closer to an
///   end of the formula. The control keeps no state for that.
/// - A formula with more than [`MAX_INPUT_NODES`] nodes or
///   [`MAX_INPUT_ITEMS`] items of a display list, or one that nests too deep,
///   is drawn as its linear text instead, in Fira Mono on one line that is never
///   broken, with the same cursor, selection and marks. At most 4,096
///   characters around the cursor are laid out.
///
/// ## Keys
///
/// In two dimensions a typed character is [`Edit::TypeChar`], and the control
/// also handles the commands that move the cursor to an end of the line or to a
/// hole and those that select. Its own table, `CURSOR_LINE_BINDINGS`, gives it
/// `MOVE_UP` and `MOVE_DOWN` for the keys `Up` and `Down`:
///
/// - The cursor goes to the closest place above or below it that the layout has,
///   as [`MathBoxes::vertical`](kosmo_math_layout::MathBoxes::vertical) says,
///   with [`Edit::MoveTo`]. Where there is none, and in a formula that is drawn
///   as its linear text, the command goes on to the ancestors and the
///   application.
/// - Pressed again, they keep to the place across the line at which the first
///   one started. Any other command ends that, handled or not, and so does a
///   change of the line or of its cursor from elsewhere. The control keeps the
///   place in its presentation state.
/// - A key that comes before the formula it is meant for is laid out waits for
///   the next round.
///
/// # Accessibility
///
/// Its accessibility node is a `Role::TextInput` named by its name, whose
/// value is the linear text of the line with U+25A1 for each hole, however the
/// control shows the line.
///
/// Which holes a line has depends on what it is read as. [`Formula::new`]
/// reads it as an expression to be evaluated, and
/// [`Formula::with_start`] from another start symbol, such as that of the
/// condition that solving an inequality takes.
///
/// ```
/// use kosmo_math_controls::{Edit, Formula};
/// use kosmo_math_model::{EditBuffer, Start};
///
/// let mut line = EditBuffer::new();
/// line.insert_text("1/")?;
/// let control = Formula::new("Input", &line, |edit: Edit| edit);
/// assert_eq!(control.name(), "Input");
/// assert_eq!(control.value(), "1/\u{25a1}");
///
/// // As a condition the line also has to compare its value with another.
/// let mut line = EditBuffer::new();
/// line.insert_text("x^2")?;
/// let control = Formula::with_start("Input", &line, Start::Condition, |edit: Edit| edit);
/// assert_eq!(control.value(), "x^2\u{25a1}");
///
/// // The key `/` inserts a fraction, which the control can show as one.
/// let mut line = EditBuffer::new();
/// for key in "1/2".chars() {
///     line.type_char(key)?;
/// }
/// let control = Formula::two_dimensional("Input", &line, Start::Input, |edit: Edit| edit);
/// assert_eq!(control.value(), "1/2");
/// # Ok::<(), kosmo_math_model::Rejected>(())
/// ```
pub struct Formula<M> {
    name: String,
    /// The laid-out text, one character for each cell.
    text: String,
    cells: Vec<Mark>,
    /// The index of the cell at whose left edge the cursor stands.
    cursor: usize,
    value: String,
    /// What the control shows instead of the text when it shows the line in
    /// two dimensions.
    formula: Option<TwoDimensional>,
    message: fn(Edit) -> M,
}

/// A line in two dimensions, with what its keys need to know of it.
#[derive(Clone, Debug)]
struct TwoDimensional {
    leaf: Leaf,
    marks: Marks,
    start: Start,
    cursor: Position,
    version: SourceVersion,
}

impl TwoDimensional {
    /// A cursor at `place` of this very line, as [`Goal::at`] has it.
    const fn at(&self, place: Position) -> [u64; 3] {
        [place.block.get(), place.index as u64, self.version.get()]
    }

    /// Where the goal that `state` keeps for the cursor is. None that is for
    /// another line or for another place.
    fn goal(&self, state: &State) -> Option<Fx> {
        let goal = state.goal()?;
        (goal.at == self.at(self.cursor)).then_some(goal.x)
    }
}

impl<M> Formula<M> {
    /// The control named `name` over `line`, whose edits `message` turns
    /// into messages of the application. The holes are those of the line read
    /// from `Start::Input`.
    pub fn new(name: impl Into<String>, line: &EditBuffer, message: fn(Edit) -> M) -> Formula<M> {
        Formula::with_start(name, line, Start::Input, message)
    }

    /// The control as [`Formula::new`] makes it, with the holes that the line
    /// has when it is read from the start symbol `start`.
    pub fn with_start(
        name: impl Into<String>,
        line: &EditBuffer,
        start: Start,
        message: fn(Edit) -> M,
    ) -> Formula<M> {
        let written = linear_text(&line.snapshot().content(), start, Writing::Shown);
        Formula::of(name, line, written, message)
    }

    /// The control as [`Formula::with_start`] makes it, but in two dimensions,
    /// as the documentation of the [type](Formula#in-two-dimensions) says.
    pub fn two_dimensional(
        name: impl Into<String>,
        line: &EditBuffer,
        start: Start,
        message: fn(Edit) -> M,
    ) -> Formula<M> {
        let snapshot = line.snapshot();
        let items = snapshot.content();
        let written = linear_text(&items, start, Writing::Shown);
        let tree = PresentationTree::of_structure(&items, start);
        let selection = line.selection().map(Selection::fragment);
        let (content, marks) = Content::new(tree, &written, line.cursor(), selection);
        Formula {
            formula: Some(TwoDimensional {
                leaf: Leaf::new(content),
                marks,
                start,
                cursor: line.cursor(),
                version: line.version(),
            }),
            ..Formula::of(name, line, written, message)
        }
    }

    /// The control over `line`, whose linear text is `written`.
    fn of(
        name: impl Into<String>,
        line: &EditBuffer,
        written: LinearText,
        message: fn(Edit) -> M,
    ) -> Formula<M> {
        let place = written
            .offset(line.cursor())
            .unwrap_or(written.text().len());
        let mut cells = Vec::with_capacity(written.text().len() + 1);
        let mut text = String::with_capacity(written.text().len() + 1);
        let mut cursor = None;
        for part in written.parts() {
            for (at, c) in written
                .text()
                .get(part.bytes.clone())
                .unwrap_or_default()
                .char_indices()
            {
                if part.bytes.start + at >= place {
                    cursor.get_or_insert(cells.len());
                }
                let (mark, shown) = match part.kind {
                    PartKind::Hole(kind) => hole_mark(kind),
                    _ => (Mark::Char, c),
                };
                cells.push(mark);
                text.push(shown);
            }
        }
        let cursor = cursor.unwrap_or(cells.len());
        cells.push(Mark::End);
        text.push(PLACE);
        Formula {
            name: name.into(),
            text,
            cells,
            cursor,
            value: written.into_text(),
            formula: None,
            message,
        }
    }

    /// The control's name, the name of its accessibility node.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The value of its accessibility node: the linear text of the line with
    /// U+25A1 for each hole.
    pub fn value(&self) -> &str {
        &self.value
    }
}

/// The mark of a hole and the character that holds its place.
const fn hole_mark(kind: HoleKind) -> (Mark, char) {
    match kind {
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
            formula: self.formula.clone(),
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
            .field("formula", &self.formula)
            .finish_non_exhaustive()
    }
}

impl<M> Formula<M> {
    /// Moves the cursor one line up or down.
    fn move_vertically<A: App<Message = M>>(
        &self,
        up: bool,
        cx: &mut Context<'_, A, State>,
    ) -> Handling {
        let Some(formula) = &self.formula else {
            return Handling::Unhandled;
        };
        let goal = formula.goal(cx.state());
        let vertical = match cx.measured::<Content>() {
            Some((_, Some(laid))) => laid.vertical(&formula.marks, goal, up),
            // Nothing is drawn.
            Some((_, None)) => Vertical::Nowhere,
            None => Vertical::Unknown,
        };
        match vertical {
            Vertical::To(place, x) => {
                let at = formula.at(place);
                cx.state_mut().set_goal(Some(Goal { x, at }));
                cx.message((self.message)(Edit::MoveTo(place)));
                Handling::Handled
            }
            Vertical::Nowhere => Handling::Unhandled,
            Vertical::Unknown => {
                cx.defer();
                Handling::Unhandled
            }
        }
    }
}

impl<A: App> Control<A> for Formula<A::Message> {
    type State = State;

    fn kind(&self) -> Kind {
        Kind::new("formula")
    }

    fn bindings(&self) -> &'static [Binding] {
        match self.formula {
            Some(_) => CURSOR_LINE_BINDINGS,
            None => &[],
        }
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
        if let MOVE_UP | MOVE_DOWN = command.id {
            return self.move_vertically(command.id == MOVE_UP, cx);
        }
        if cx.state().goal().is_some() {
            cx.state_mut().set_goal(None);
        }
        let edit = match &self.formula {
            Some(formula) => Edit::in_two_dimensions(command, formula.start),
            None => Edit::of(command),
        };
        let Some(edit) = edit else {
            return Handling::Unhandled;
        };
        cx.message((self.message)(edit));
        Handling::Handled
    }

    fn layout(&self, _: &State) -> Node<'_> {
        match &self.formula {
            Some(formula) => Node::Measured {
                leaf: &formula.leaf,
                size: FontSize::Body,
            },
            None => Node::Text(Text::new(&self.text, Font::Mono, FontSize::Body)),
        }
    }

    fn accessibility(&self, _: &State, node: &mut accesskit::Node) {
        node.set_role(Role::TextInput);
        node.set_label(self.name.as_str());
        node.set_value(self.value.as_str());
    }

    fn draw(&self, cx: &mut DrawContext<'_, State>) {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-math-controls::formula");
        if let Some(formula) = &self.formula {
            if let Some(Some(laid)) = cx.measured::<Content>() {
                laid.draw(&formula.marks, cx);
            }
            return;
        }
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
                .filter(|(_, mark)| marks.contains(mark))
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
        for (index, mark) in self.cells.iter().enumerate() {
            let shape = match mark {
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
