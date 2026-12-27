//! The formula editing control and the messages of its editing operations.

use std::fmt;

use kosmo_controls::{Goal, State};
use kosmo_math_model::presentation::PresentationTree;
use kosmo_math_model::version::SourceVersion;
use kosmo_math_model::{
    EditBuffer, Fragment, Insertion, InvalidKind, LinearText, PartKind, Place, Position, Rejected, Selection,
    SlotRole, Start, Writing, linear_text,
};
use kosmo_platform::accesskit::{self, Invalid, Role};
use kosmo_types::Fx;
use kosmo_ui::{
    App, Binding, CURSOR_LINE_BINDINGS, Context, Control, DELETE_BACKWARD, DrawContext,
    EXTEND_LEFT, EXTEND_RIGHT, FontSize, Handling, INSERT_TEXT, Kind, Leaf, MOVE_DOWN, MOVE_LEFT,
    MOVE_RIGHT, MOVE_TO_END, MOVE_TO_START, MOVE_UP, MessageId, NEXT_HOLE, Node, PREVIOUS_HOLE,
    Phase, SELECT_ALL,
};

mod leaf;

pub use leaf::{MAX_INPUT_COMMANDS, MAX_INPUT_ITEMS, MAX_INPUT_NODES};

use leaf::{Content, Marks, Vertical};

/// An editing operation of a line, the message that the formula editing
/// control outputs for a command.
///
/// Each operation is one method of `EditBuffer`, which [`Edit::apply`] calls,
/// and typing a `(` calls a second one: the application applies the operation
/// to the line in its model when `update` handles the message.
///
/// ```
/// use kosmo_math_controls::Edit;
/// use kosmo_math_model::EditBuffer;
///
/// let mut line = EditBuffer::new();
/// Edit::TypeChar('1').apply(&mut line)?;
/// Edit::TypeChar('2').apply(&mut line)?;
/// Edit::MoveLeft.apply(&mut line)?;
/// Edit::DeleteBackward.apply(&mut line)?;
/// assert_eq!(line.items().len(), 1);
/// assert_eq!(line.cursor().index, 0);
/// assert!(Edit::TypeChar(';').apply(&mut line).is_err());
/// # Ok::<(), kosmo_math_model::Rejected>(())
/// ```
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Edit {
    /// Types the character at the cursor, where `/` makes a fraction and `^` a
    /// superscript: `EditBuffer::type_char`. A `(` then makes a template of the
    /// name of a function that has one: `EditBuffer::complete_function`.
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
    /// Puts a template, a call of a function or a name in at the cursor:
    /// `EditBuffer::insert`. No command gives it: the
    /// [panel](crate::InsertPanel) does.
    Insert(Insertion),
}

impl Edit {
    /// The operation of `command` for a control that reads the line from
    /// `start`, if it has one. `MOVE_UP` and `MOVE_DOWN` have none, since where
    /// they lead is a matter of the layout, and neither has `INSERT_TEXT`
    /// without a character.
    pub fn of(command: &kosmo_ui::Command, start: Start) -> Option<Edit> {
        match command.id {
            INSERT_TEXT => command.text.map(Edit::TypeChar),
            DELETE_BACKWARD => Some(Edit::DeleteBackward),
            MOVE_LEFT => Some(Edit::MoveLeft),
            MOVE_RIGHT => Some(Edit::MoveRight),
            MOVE_TO_START => Some(Edit::MoveToStart),
            MOVE_TO_END => Some(Edit::MoveToEnd),
            EXTEND_LEFT => Some(Edit::ExtendLeft),
            EXTEND_RIGHT => Some(Edit::ExtendRight),
            SELECT_ALL => Some(Edit::SelectAll),
            PREVIOUS_HOLE => Some(Edit::MoveToPreviousHole(start)),
            NEXT_HOLE => Some(Edit::MoveToNextHole(start)),
            _ => None,
        }
    }

    /// Applies the operation to `line` by calling the one method of
    /// `EditBuffer` that it names. A `(` that is typed behind the name of a
    /// function with a template is two edits: the character, and then
    /// `EditBuffer::complete_function`. A rejected edit changes nothing, as
    /// `EditBuffer` states; moving the cursor cannot fail.
    pub fn apply(self, line: &mut EditBuffer) -> Result<(), Rejected> {
        match self {
            Edit::TypeChar(c) => {
                line.type_char(c)?;
                if c == '(' {
                    line.complete_function()?;
                }
            }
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
            Edit::Insert(insertion) => return line.insert(insertion),
        }
        Ok(())
    }
}

/// The formula editing control: a line that the application's model holds, in
/// two dimensions with its holes, its cursor and its selection, and the
/// messages of the editing operations that the commands of key presses give.
///
/// The control keeps no editing structure: its value is what the view
/// takes from the model's `EditBuffer` when it builds the control, and an
/// edit reaches the line only as a message. Its presentation state is
/// `kosmo_controls::State`, which it shares with the basic
/// controls so that one control enum of an application holds both.
///
/// It sets the formula as the [read-only formula control](crate::MathView)
/// does: a template in two dimensions, any other item as it was typed, and the
/// mark of each hole in `ColorToken::TextSecondary`.
///
/// - The cursor is one em high in the font size of the place where it stands,
///   so it is lower in an exponent. It is drawn in `ColorToken::Accent` and
///   does not blink.
/// - The selection is a rectangle in `ColorToken::Selection` behind the
///   formula. The cursor is at the end of it that moves, in
///   `ColorToken::Text`, which can be told from the selection.
/// - The part that an error is about, once [`with_error`](Formula::with_error)
///   has given it, is in `ColorToken::Error` with a line below it. Nothing
///   moves for it.
/// - The box is at least as high as a line of text, so the first characters
///   move nothing that is below.
/// - In a box that is smaller than the formula everything is moved by whole
///   pixels, so that the cursor is in the middle of the box, or closer to an
///   end of the formula. The control keeps no state for that.
/// - A formula with more than [`MAX_INPUT_NODES`] nodes, [`MAX_INPUT_COMMANDS`]
///   commands or [`MAX_INPUT_ITEMS`] items of a display list, or one that nests
///   too deep, is drawn as its linear text instead, in Fira Mono on one line that is never
///   broken, with the same cursor, selection and marks. At most 4,096
///   characters around the cursor are laid out. A formula that only the mark of
///   an error takes beyond a bound is drawn in two dimensions without it.
///
/// # Keys
///
/// When the control is the focused control, it handles the commands that type,
/// delete, move the cursor and select in the target phase. For each it outputs
/// the [`Edit`] given to the function `message`, which turns it into a message
/// of the application. Any other command, such as `EVALUATE_SELECTION` and
/// `CANCEL_JOB`, goes on to its ancestors and the application.
///
/// Its own table, `CURSOR_LINE_BINDINGS`, gives it `MOVE_UP` and `MOVE_DOWN` for
/// the keys `Up` and `Down`:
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
/// value is the linear text of the line with U+25A1 for each hole. Its
/// description says where the cursor is, once [`described`](Formula::described)
/// has given the text. With an error the node is invalid, and the description
/// starts with what the error is.
///
/// ```
/// use kosmo_math_controls::{Edit, Formula};
/// use kosmo_math_model::{EditBuffer, Start};
///
/// // The key `/` makes a fraction.
/// let mut line = EditBuffer::new();
/// for key in "1/".chars() {
///     line.type_char(key)?;
/// }
/// let control = Formula::new("Input", &line, Start::Input, |edit: Edit| edit);
/// assert_eq!(control.name(), "Input");
/// assert_eq!(control.value(), "1/\u{25a1}");
///
/// // As a condition the line also has to compare its value with another.
/// let mut line = EditBuffer::new();
/// line.insert_text("2*x")?;
/// let control = Formula::new("Input", &line, Start::Condition, |edit: Edit| edit);
/// assert_eq!(control.value(), "2*x\u{25a1}");
/// # Ok::<(), kosmo_math_model::Rejected>(())
/// ```
pub struct Formula<M> {
    name: String,
    source: Box<Source>,
    /// The message that says where the cursor is.
    place: MessageId,
    description: Option<String>,
    leaf: Leaf,
    marks: Marks,
    start: Start,
    cursor: Position,
    version: SourceVersion,
    message: fn(Edit) -> M,
}

/// What the content and the description of a control are made of.
#[derive(Clone)]
struct Source {
    written: LinearText,
    tree: Option<PresentationTree>,
    selection: Option<Fragment>,
    /// The text that says where the cursor is.
    place: Option<String>,
    /// What the error is that a part of the formula is marked for.
    error: Option<String>,
}

impl<M> Formula<M> {
    /// The control named `name` over `line`, whose edits `message` turns
    /// into messages of the application. Which holes the line has depends on
    /// the start symbol `start` that it is read from, such as that of the
    /// condition that solving an inequality takes.
    pub fn new(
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
        let cursor = line.cursor();
        let (content, marks) = Content::new(tree.clone(), &written, cursor, selection, None);
        Formula {
            name: name.into(),
            place: place_of(line, &written),
            description: None,
            leaf: Leaf::new(content),
            marks,
            start,
            cursor,
            version: line.version(),
            source: Box::new(Source {
                written,
                tree,
                selection,
                place: None,
                error: None,
            }),
            message,
        }
    }

    /// The control with a description of where the cursor is, which `text`
    /// gives in the language of the interface. A place where something is
    /// missing comes before the slot that it is in, and the innermost slot
    /// before those around it.
    ///
    /// ```
    /// use kosmo_math_controls::{Edit, Formula};
    /// use kosmo_math_model::{EditBuffer, Start};
    /// use kosmo_ui::{Catalog, Locale};
    ///
    /// let catalog = Catalog::builtin(Locale::En)?;
    /// let mut line = EditBuffer::new();
    /// for key in "1/2".chars() {
    ///     line.type_char(key).unwrap();
    /// }
    /// let control = Formula::new("Input", &line, Start::Input, |edit: Edit| edit)
    ///     .described(|id| catalog.format(id, &[]).unwrap_or_default());
    /// assert_eq!(control.description(), Some("In the denominator"));
    /// # Ok::<(), kosmo_ui::L10nError>(())
    /// ```
    pub fn described(mut self, text: impl FnOnce(MessageId) -> String) -> Formula<M> {
        self.source.place = Some(text(self.place));
        self.describe();
        self
    }

    /// The control with the part of the formula marked that an error is about,
    /// as [`PresentationTree::marked`] finds it. The text says what the error is,
    /// for whoever cannot see the mark.
    ///
    /// The place has to be of the very line that the control is over: a mark of
    /// an older one is the application's to leave out.
    ///
    /// ```
    /// use kosmo_math_controls::{Edit, Formula};
    /// use kosmo_math_model::{EditBuffer, Fragment, Place, Start};
    ///
    /// let mut line = EditBuffer::new();
    /// line.insert_text("sin(1,2)")?;
    /// let comma = Fragment::new(line.cursor().block, 5..6).unwrap();
    /// let control = Formula::new("Input", &line, Start::Input, |edit: Edit| edit)
    ///     .with_error(Place::Fragment(comma), "This comma is one too many");
    /// assert_eq!(control.description(), Some("This comma is one too many"));
    /// # Ok::<(), kosmo_math_model::Rejected>(())
    /// ```
    pub fn with_error(mut self, place: Place, text: impl Into<String>) -> Formula<M> {
        let source = &self.source;
        let (content, marks) = Content::new(
            source.tree.clone(),
            &source.written,
            self.cursor,
            source.selection,
            Some(place),
        );
        (self.leaf, self.marks) = (Leaf::new(content), marks);
        self.source.error = Some(text.into());
        self.describe();
        self
    }

    /// The error comes first: it is what is new.
    fn describe(&mut self) {
        let parts = [&self.source.error, &self.source.place];
        let parts: Vec<&str> = parts.into_iter().flatten().map(String::as_str).collect();
        self.description = (!parts.is_empty()).then(|| parts.join("\n"));
    }

    /// The control's name, the name of its accessibility node.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The value of its accessibility node: the linear text of the line with
    /// U+25A1 for each hole.
    pub fn value(&self) -> &str {
        self.source.written.text()
    }

    /// The description of its accessibility node, which says what the error is
    /// and, on a line of its own, where the cursor is.
    pub fn description(&self) -> Option<&str> {
        self.description.as_deref()
    }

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

    /// Moves the cursor one line up or down.
    fn move_vertically<A: App<Message = M>>(
        &self,
        up: bool,
        cx: &mut Context<'_, A, State>,
    ) -> Handling {
        let goal = self.goal(cx.state());
        let vertical = match cx.measured::<Content>() {
            Some((_, Some(laid))) => laid.vertical(&self.marks, goal, up),
            // Nothing is drawn.
            Some((_, None)) => Vertical::Nowhere,
            None => Vertical::Unknown,
        };
        match vertical {
            Vertical::To(place, x) => {
                let at = self.at(place);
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

/// The message that says what is wrong with a part of a line that is invalid
/// for the reason `kind`.
pub const fn explanation_of_invalid(kind: InvalidKind) -> MessageId {
    match kind {
        InvalidKind::MalformedNumber => MessageId::WrongNumber,
        InvalidKind::SurplusRightBracket => MessageId::WrongBracket,
        InvalidKind::SurplusComma => MessageId::WrongComma,
        InvalidKind::MisplacedCondition => MessageId::WrongCondition,
        InvalidKind::MisplacedEquals => MessageId::WrongEquals,
        InvalidKind::NotAName => MessageId::WrongName,
        InvalidKind::RepeatedName => MessageId::WrongRepeatedName,
        InvalidKind::UnreadableCharacter => MessageId::WrongCharacter,
        // An unexpected token, and a kind that a later release adds.
        _ => MessageId::WrongToken,
    }
}

/// The message that says where the cursor of `line` is, whose linear text is
/// `written`.
fn place_of(line: &EditBuffer, written: &LinearText) -> MessageId {
    let cursor = line.cursor();
    let at_the_cursor = |part: &kosmo_math_model::TextPart| {
        let place = (part.items.block(), part.items.start());
        matches!(part.kind, PartKind::Hole(_)) && place == (cursor.block, cursor.index)
    };
    if written.parts().iter().any(at_the_cursor) {
        return MessageId::CursorAtHole;
    }
    match line.slot(cursor.block).map(|slot| slot.role) {
        Some(SlotRole::Numerator) => MessageId::CursorInNumerator,
        Some(SlotRole::Denominator) => MessageId::CursorInDenominator,
        Some(SlotRole::Exponent) => MessageId::CursorInExponent,
        Some(SlotRole::Radicand) => MessageId::CursorInRadicand,
        Some(SlotRole::Degree) => MessageId::CursorInDegree,
        Some(SlotRole::Content) => MessageId::CursorInAbsolute,
        Some(SlotRole::Condition) => MessageId::CursorInCondition,
        Some(SlotRole::Value) => MessageId::CursorInValue,
        Some(SlotRole::Otherwise) => MessageId::CursorInOtherwise,
        // The line itself, and a role that a later release adds.
        _ => MessageId::CursorInLine,
    }
}

impl<M> Clone for Formula<M> {
    fn clone(&self) -> Formula<M> {
        Formula {
            name: self.name.clone(),
            source: self.source.clone(),
            place: self.place,
            description: self.description.clone(),
            leaf: self.leaf.clone(),
            marks: self.marks.clone(),
            start: self.start,
            cursor: self.cursor,
            version: self.version,
            message: self.message,
        }
    }
}

impl<M> fmt::Debug for Formula<M> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Formula")
            .field("name", &self.name)
            .field("value", &self.value())
            .field("place", &self.place)
            .field("error", &self.source.error)
            .field("leaf", &self.leaf)
            .field("marks", &self.marks)
            .finish_non_exhaustive()
    }
}

impl<A: App> Control<A> for Formula<A::Message> {
    type State = State;

    fn kind(&self) -> Kind {
        Kind::new("formula")
    }

    fn bindings(&self) -> &'static [Binding] {
        CURSOR_LINE_BINDINGS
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
        let Some(edit) = Edit::of(command, self.start) else {
            return Handling::Unhandled;
        };
        cx.message((self.message)(edit));
        Handling::Handled
    }

    fn layout(&self, _: &State) -> Node<'_> {
        Node::Measured {
            leaf: &self.leaf,
            size: FontSize::Body,
        }
    }

    fn accessibility(&self, _: &State, node: &mut accesskit::Node) {
        node.set_role(Role::TextInput);
        node.set_label(self.name.as_str());
        node.set_value(self.value());
        if self.source.error.is_some() {
            node.set_invalid(Invalid::True);
        }
        if let Some(description) = self.description() {
            node.set_description(description);
        }
    }

    fn draw(&self, cx: &mut DrawContext<'_, State>) {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-math-controls::formula");
        if let Some(Some(laid)) = cx.measured::<Content>() {
            laid.draw(&self.marks, cx);
        }
    }
}
