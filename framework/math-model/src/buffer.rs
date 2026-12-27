//! The editing buffer of one line, its operations and its snapshots.

mod insertion;
mod selection;
mod templates;

pub use insertion::Insertion;

use std::fmt;

use crate::call::CallAtCursor;
use crate::linear_text::with_templates;
use crate::parse::{self, parse};
use crate::structure::{Content, Fragment, Item, NodeId, Position, Selection, Slot, Structure};
use crate::tree::{Items, OperationTree, Start};
use crate::version::SourceVersion;
use crate::{Completeness, MAX_INSERT_BYTES, MAX_ITEMS, MAX_PARSE_DEPTH, Token};

/// Whether a character may be typed into a line: an ASCII letter or digit,
/// `_`, `.`, `,`, `+`, `-`, `*`, `/`, `^`, `=`, `<`, `>`, `!`, `(`, `)` or a
/// space.
pub(crate) const fn in_character_set(c: char) -> bool {
    c.is_ascii_alphanumeric()
        || matches!(
            c,
            '_' | '.' | ',' | '+' | '-' | '*' | '/' | '^' | '=' | '<' | '>' | '!' | '(' | ')' | ' '
        )
}

/// Why an edit was rejected. A rejected edit changes nothing: not the
/// items, the cursor, the selection or the source version.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Rejected {
    /// The character is not in the character set.
    Character(char),
    /// The text or fragment to insert is longer than `MAX_INSERT_BYTES`.
    InsertTooLong,
    /// The line would hold more than `MAX_ITEMS` items.
    TooManyItems,
    /// The depth of the line would exceed `MAX_PARSE_DEPTH`.
    TooDeep,
    /// A bracket has no partner: in a slot of the template that would be taken
    /// apart, or in the selection that would become the argument of a function.
    UnpairedBracket,
    /// The fragment does not lie in the snapshot.
    NotInSnapshot,
    /// The source version is at its maximum, so the content cannot change.
    VersionExhausted,
}

impl fmt::Display for Rejected {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Rejected::Character(c) => write!(f, "the character {c:?} cannot be typed"),
            Rejected::InsertTooLong => {
                write!(f, "an insertion holds at most {MAX_INSERT_BYTES} bytes")
            }
            Rejected::TooManyItems => write!(f, "a line holds at most {MAX_ITEMS} items"),
            Rejected::TooDeep => write!(
                f,
                "templates, brackets and unary minus signs nest at most {MAX_PARSE_DEPTH} deep"
            ),
            Rejected::UnpairedBracket => write!(
                f,
                "a bracket has no partner; add the partner or delete the bracket first"
            ),
            Rejected::NotInSnapshot => write!(f, "the fragment does not lie in the snapshot"),
            Rejected::VersionExhausted => write!(f, "the source version is at its maximum"),
        }
    }
}

impl std::error::Error for Rejected {}

/// The editing buffer of one line of input: its blocks, the cursor, the
/// selection and the source version. The cursor stands in the root block or in
/// a slot of a template, and a selection is a range of items of its block.
///
/// Every edit is checked before it is applied, and a rejected edit changes
/// nothing. An accepted edit that changes the items increases the source
/// version by exactly 1; cursor and selection commands and edits that leave
/// the items as they were do not change it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditBuffer {
    structure: Structure,
    cursor: Position,
    /// The anchor of the selection, an index into the block of the cursor;
    /// never equal to that of the cursor.
    anchor: Option<usize>,
    version: SourceVersion,
}

impl Default for EditBuffer {
    fn default() -> Self {
        Self::new()
    }
}

impl EditBuffer {
    /// An empty line with the cursor at its start, no selection and source
    /// version 0.
    pub fn new() -> EditBuffer {
        EditBuffer {
            structure: Structure::new(),
            cursor: LINE_START,
            anchor: None,
            version: SourceVersion::default(),
        }
    }

    /// The identity of the root block, which keeps it for the life of the
    /// buffer.
    pub fn root(&self) -> NodeId {
        self.structure.root()
    }

    /// The items of the line, in which a template is one item.
    pub fn items(&self) -> &[Item] {
        self.structure.content().root_items()
    }

    /// The cursor.
    pub fn cursor(&self) -> Position {
        self.cursor
    }

    /// What the block `block` is for and where its template stands, or `None`
    /// for the root block and for a block that the line does not have.
    pub fn slot(&self, block: NodeId) -> Option<Slot> {
        self.structure.content().slot(block)
    }

    /// The start symbol from which what stands at the cursor is read: that of
    /// the slot around it, or `line`, that of the line, outside every slot.
    ///
    /// ```
    /// use kosmo_math_model::{EditBuffer, Start, TemplateKind};
    ///
    /// let mut line = EditBuffer::new();
    /// line.insert_template(TemplateKind::Piecewise)?;
    /// // In the condition, and before it in the value.
    /// assert_eq!(line.start_at_cursor(Start::Input), Start::Condition);
    /// line.move_left();
    /// assert_eq!(line.start_at_cursor(Start::Condition), Start::Input);
    /// line.move_left();
    /// assert_eq!(line.start_at_cursor(Start::Condition), Start::Condition);
    /// # Ok::<(), kosmo_math_model::Rejected>(())
    /// ```
    pub fn start_at_cursor(&self, line: Start) -> Start {
        let content = self.structure.content();
        content.start(self.cursor.block).unwrap_or(line)
    }

    /// The innermost call of a known function that has the cursor between its
    /// brackets, or in a slot of a template that is written as a function.
    ///
    /// Only the brackets and the commas in front of the cursor count, so a call
    /// that is not complete or that cannot be read has an answer too. A name in
    /// a condition, such as `and`, is not a function of a value and is passed
    /// over, as is an unknown name.
    ///
    /// ```
    /// use kosmo_math_model::{CallAtCursor, EditBuffer};
    ///
    /// let mut line = EditBuffer::new();
    /// line.insert_text("root(sin(1)+x^2, ")?;
    /// let call = CallAtCursor { function: "root", argument: 1 };
    /// assert_eq!(line.call_at_cursor(), Some(call));
    /// # Ok::<(), kosmo_math_model::Rejected>(())
    /// ```
    pub fn call_at_cursor(&self) -> Option<CallAtCursor> {
        self.structure.content().call_at(self.cursor)
    }

    /// Where the cursor is, for a record: its index in the root block, or in a
    /// slot the way to it from the outside, as the index of each template with
    /// the name of the slot, and then the index in the innermost one.
    ///
    /// ```
    /// use kosmo_math_model::EditBuffer;
    ///
    /// let mut line = EditBuffer::new();
    /// for key in "1+x^2".chars() {
    ///     line.type_char(key)?;
    /// }
    /// // Behind the 2 in the exponent of the item 3.
    /// assert_eq!(line.cursor_path(), "3.exponent.1");
    /// line.move_right();
    /// assert_eq!(line.cursor_path(), "4");
    /// # Ok::<(), kosmo_math_model::Rejected>(())
    /// ```
    pub fn cursor_path(&self) -> String {
        let mut block = self.cursor.block;
        let mut path = self.cursor.index.to_string();
        while let Some(Slot { role, template }) = self.slot(block) {
            path = format!("{}.{}.{path}", template.index, role.name());
            block = template.block;
        }
        path
    }

    /// The selection, if any.
    pub fn selection(&self) -> Option<Selection> {
        self.anchor
            .map(|anchor| Selection::new(self.at(anchor), self.cursor))
    }

    /// The source version.
    pub fn version(&self) -> SourceVersion {
        self.version
    }

    /// Whether the line is complete, incomplete with its holes, or invalid.
    ///
    /// With the feature `call-probes`, which only the command line turns on,
    /// each call records the call probe `kosmo-math-model::completeness` of
    /// `kosmo-testkit`; without it no probe code is compiled.
    pub fn completeness(&self) -> Completeness {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-math-model::completeness");
        line_tree(self.structure.content(), Start::Input).completeness()
    }

    /// An immutable copy of the content and the source version, which does
    /// not borrow the buffer.
    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            content: self.structure.content().clone(),
            version: self.version,
        }
    }

    /// An immutable capture of the line's content, cursor and selection for
    /// local undo and redo.
    pub fn state(&self) -> EditState {
        EditState {
            content: self.structure.content().clone(),
            cursor: self.cursor,
            anchor: self.anchor,
        }
    }

    /// Restores the line's content, cursor and selection from `state`.
    ///
    /// The buffer checks character set, length and depth limits before
    /// changing anything. Templates and their slots come back with the
    /// identities that they had, and the counter of identities never goes
    /// back. When the content differs from the current content, the source
    /// version increases by exactly 1 and `Ok(true)` is returned; if the
    /// version is already at its maximum, [`Rejected::VersionExhausted`] is
    /// returned and nothing changes. When it is the same, only the cursor and
    /// selection are restored, the source version stays as it is and
    /// `Ok(false)` is returned.
    ///
    /// With the feature `call-probes`, which only the command line turns on,
    /// each call records the call probe `kosmo-math-model::restore` of
    /// `kosmo-testkit`; without it no probe code is compiled.
    pub fn restore(&mut self, state: &EditState) -> Result<bool, Rejected> {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-math-model::restore");
        for item in state.content.all_items() {
            if let Item::Char(c) = *item
                && !in_character_set(c)
            {
                return Err(Rejected::Character(c));
            }
        }
        let changed = state.content != *self.structure.content();
        if changed {
            check_limits(&state.content)?;
            self.version = self.version.next().ok_or(Rejected::VersionExhausted)?;
            self.structure.set_content(state.content.clone());
        }
        self.cursor = self.within(state.cursor);
        self.anchor = state
            .anchor
            .filter(|&anchor| anchor <= self.block().len() && anchor != self.cursor.index);
        Ok(changed)
    }

    /// Inserts a character at the cursor, replacing the selection if there is
    /// one, and puts the cursor after it.
    ///
    /// With the feature `call-probes`, which only the command line turns on,
    /// each call records the call probe `kosmo-math-model::edit` of
    /// `kosmo-testkit`; without it no probe code is compiled.
    pub fn insert_char(&mut self, c: char) -> Result<(), Rejected> {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-math-model::edit");
        if !in_character_set(c) {
            return Err(Rejected::Character(c));
        }
        self.replace_selection(&[Item::Char(c)])
    }

    /// Inserts text at the cursor, replacing the selection if there is one,
    /// and puts the cursor after it. The text is inserted whole or not at
    /// all: text longer than `MAX_INSERT_BYTES` bytes or with a character
    /// outside the character set is rejected.
    ///
    /// With the feature `call-probes`, which only the command line turns on,
    /// each call records the call probe `kosmo-math-model::edit` of
    /// `kosmo-testkit`; without it no probe code is compiled.
    pub fn insert_text(&mut self, text: &str) -> Result<(), Rejected> {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-math-model::edit");
        self.replace_selection(&items_of_text(text)?)
    }

    /// Inserts a copy of a fragment of a snapshot at the cursor, replacing
    /// the selection if there is one, and puts the cursor after it.
    ///
    /// Templates of the fragment are copied with their slots and take new
    /// identities.
    ///
    /// When the fragment is not a single operand (a number, a name, a call, a
    /// template or a bracketed expression) and a value is missing where it
    /// goes, the copy is put in brackets, so that it stays one operand: the line
    /// `x+1`
    /// inserted after `2*` gives `2*(x+1)`. Where a whole line, condition,
    /// binding or name is missing, or an argument that the call has no comma
    /// for yet, the copy is inserted as it is. A fragment with a comparison,
    /// an equals sign or a comma outside its brackets is inserted as it is
    /// everywhere, since brackets hold one value: `x > 0` inserted after `2*`
    /// gives `2*x > 0`. A fragment whose brackets do not pair is put in
    /// brackets too, but the added brackets can then pair with brackets of the
    /// copy or of the line, so the copy need not stay one operand: `x)*2`
    /// inserted after `(3-` gives `(3-(x)*2)`, which is complete but groups
    /// differently from typing the same characters, `(3-x)*2`.
    ///
    /// The fragment must come from `snapshot`, such as its
    /// [`line`](Snapshot::line) or the range of an error about it: only a
    /// range outside the snapshot is detected, as
    /// [`Rejected::NotInSnapshot`].
    ///
    /// With the feature `call-probes`, which only the command line turns on,
    /// each call records the call probe `kosmo-math-model::edit` of
    /// `kosmo-testkit`; without it no probe code is compiled.
    pub fn insert_fragment(
        &mut self,
        snapshot: &Snapshot,
        fragment: Fragment,
    ) -> Result<(), Rejected> {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-math-model::edit");
        let source = snapshot
            .content_of(fragment)
            .ok_or(Rejected::NotInSnapshot)?;
        // Every character of the character set is one byte.
        if source.items().len() > MAX_INSERT_BYTES {
            return Err(Rejected::InsertTooLong);
        }
        let (items, at) = self.without_selection();
        let mut structure = self.structure.clone();
        structure.set_block(self.cursor.block, items.clone());
        let group = parse::needs_grouping(&source)
            && line_tree(structure.content(), Start::Input).needs_operand_at(self.at(at));
        let mut inserted = structure.copy(&snapshot.content, source.items());
        if group {
            inserted.insert(0, Item::Char('('));
            inserted.push(Item::Char(')'));
        }
        self.insert_into(structure, items, at, &inserted)
    }

    /// Deletes the selection, or else the character before the cursor.
    ///
    /// Behind a template the cursor moves to the end of its last slot, and at
    /// the start of a slot the template is taken apart:
    ///
    /// - without content in any slot it is removed;
    /// - the content of its only slot that has any goes back to the block
    ///   around it, except that of an exponent and of the condition of a
    ///   piecewise value;
    /// - otherwise it becomes the characters of its linear text.
    ///
    /// What takes the place of the template is put in brackets where the line
    /// would otherwise read as other operations. Some lines that are not
    /// complete read differently even so: a name directly before the brackets
    /// makes a call of them. When a bracket in a slot has no partner there, the
    /// template cannot be taken apart, which is [`Rejected::UnpairedBracket`].
    ///
    /// At the start of the line without a selection it changes nothing.
    ///
    /// With the feature `call-probes`, which only the command line turns on,
    /// each call records the call probe `kosmo-math-model::edit` of
    /// `kosmo-testkit`; without it no probe code is compiled.
    pub fn delete_backward(&mut self) -> Result<(), Rejected> {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-math-model::edit");
        if self.anchor.is_some() {
            return self.replace_selection(&[]);
        }
        let Some(before) = self.cursor.index.checked_sub(1) else {
            return self.take_apart(Edge::Start);
        };
        match self.block().get(before) {
            Some(Item::Template(..)) => {
                self.move_left();
                Ok(())
            }
            _ => self.delete_item(before),
        }
    }

    /// Deletes the selection, or else the character after the cursor.
    ///
    /// In front of a template the cursor moves to the start of its first slot,
    /// and at the end of a slot the template is taken apart as
    /// [`delete_backward`](EditBuffer::delete_backward) does it.
    ///
    /// At the end of the line without a selection it changes nothing.
    ///
    /// With the feature `call-probes`, which only the command line turns on,
    /// each call records the call probe `kosmo-math-model::edit` of
    /// `kosmo-testkit`; without it no probe code is compiled.
    pub fn delete_forward(&mut self) -> Result<(), Rejected> {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-math-model::edit");
        if self.anchor.is_some() {
            return self.replace_selection(&[]);
        }
        match self.block().get(self.cursor.index) {
            Some(Item::Template(..)) => {
                self.move_right();
                Ok(())
            }
            Some(Item::Char(_)) => self.delete_item(self.cursor.index),
            None => self.take_apart(Edge::End),
        }
    }

    /// Moves the cursor to the position before it, through the slots of the
    /// templates too; with a selection, to its start instead, ending the
    /// selection. At the start of the line without a selection the cursor
    /// stays.
    pub fn move_left(&mut self) {
        let before = match self.selected() {
            Some((start, _)) => Some(self.at(start)),
            None => self.structure.content().previous(self.cursor),
        };
        self.cursor = before.unwrap_or(self.cursor);
        self.anchor = None;
    }

    /// Moves the cursor to the position after it, through the slots of the
    /// templates too; with a selection, to its end instead, ending the
    /// selection. At the end of the line without a selection the cursor
    /// stays.
    pub fn move_right(&mut self) {
        let after = match self.selected() {
            Some((_, end)) => Some(self.at(end)),
            None => self.structure.content().next(self.cursor),
        };
        self.cursor = after.unwrap_or(self.cursor);
        self.anchor = None;
    }

    /// Moves the cursor to `place`, in whichever block it is, and ends the
    /// selection. When the line has no such position, nothing changes and the
    /// answer is `false`.
    pub fn move_to(&mut self, place: Position) -> bool {
        let items = self.structure.content().block(place.block);
        let is_there = items.is_some_and(|items| place.index <= items.len());
        if is_there {
            self.cursor = place;
            self.anchor = None;
        }
        is_there
    }

    /// Moves the cursor to the start of the line and ends the selection.
    pub fn move_to_start(&mut self) {
        self.cursor = LINE_START;
        self.anchor = None;
    }

    /// Moves the cursor to the end of the line and ends the selection.
    pub fn move_to_end(&mut self) {
        self.cursor = self.structure.content().end(self.root());
        self.anchor = None;
    }

    /// Selects the whole line: the anchor at its start and the cursor at its
    /// end. An empty line has no selection.
    pub fn select_all(&mut self) {
        self.cursor = self.structure.content().end(self.root());
        self.anchor = (self.cursor.index > 0).then_some(0);
    }

    /// Empties the line and puts the cursor at its start. The root keeps its
    /// identity. An empty line stays as it is.
    ///
    /// With the feature `call-probes`, which only the command line turns on,
    /// each call records the call probe `kosmo-math-model::edit` of
    /// `kosmo-testkit`; without it no probe code is compiled.
    pub fn clear(&mut self) -> Result<(), Rejected> {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-math-model::edit");
        let mut structure = self.structure.clone();
        structure.set_block(self.root(), Vec::new());
        self.commit(structure, LINE_START)
    }

    /// The items of the block of the cursor.
    fn block(&self) -> &[Item] {
        let block = self.structure.content().block(self.cursor.block);
        block.unwrap_or_default()
    }

    /// The position at `index` in the block of the cursor.
    const fn at(&self, index: usize) -> Position {
        Position {
            block: self.cursor.block,
            index,
        }
    }

    /// `position` or, past the end of its block, that end.
    fn within(&self, position: Position) -> Position {
        let end = self.structure.content().end(position.block);
        Position {
            block: position.block,
            index: position.index.min(end.index),
        }
    }

    /// The selected item range, if any.
    fn selected(&self) -> Option<(usize, usize)> {
        let cursor = self.cursor.index;
        self.anchor
            .map(|anchor| (anchor.min(cursor), anchor.max(cursor)))
    }

    /// The items of the block of the cursor with the selection removed, and
    /// the place where it was or, without a selection, the cursor.
    fn without_selection(&self) -> (Vec<Item>, usize) {
        let mut items = self.block().to_vec();
        match self.selected() {
            Some((start, end)) => {
                if end <= items.len() {
                    items.drain(start..end);
                }
                (items, start)
            }
            None => (items, self.cursor.index),
        }
    }

    fn replace_selection(&mut self, inserted: &[Item]) -> Result<(), Rejected> {
        let (items, at) = self.without_selection();
        self.insert_into(self.structure.clone(), items, at, inserted)
    }

    /// Deletes the item at `index` in the block of the cursor.
    fn delete_item(&mut self, index: usize) -> Result<(), Rejected> {
        let mut items = self.block().to_vec();
        if index < items.len() {
            items.remove(index);
        }
        self.insert_into(self.structure.clone(), items, index, &[])
    }

    /// Inserts `inserted`, whose templates `structure` has, into `items`, which
    /// become those of the block of the cursor.
    fn insert_into(
        &mut self,
        mut structure: Structure,
        mut items: Vec<Item>,
        at: usize,
        inserted: &[Item],
    ) -> Result<(), Rejected> {
        // `commit` checks the same limit; this early check only avoids
        // building a line that is too long.
        if items.len() + inserted.len() > MAX_ITEMS {
            return Err(Rejected::TooManyItems);
        }
        let at = at.min(items.len());
        items.splice(at..at, inserted.iter().copied());
        structure.set_block(self.cursor.block, items);
        self.commit(structure, self.at(at + inserted.len()))
    }

    /// Puts `structure` in the place of the present one, with the cursor at
    /// `cursor` and no selection, after checking the limits. When the content
    /// is the same as before only the cursor and the selection change.
    fn commit(&mut self, mut structure: Structure, cursor: Position) -> Result<(), Rejected> {
        structure.prune();
        if structure.content() != self.structure.content() {
            check_limits(structure.content())?;
            self.version = self.version.next().ok_or(Rejected::VersionExhausted)?;
            self.structure = structure;
        }
        self.cursor = self.within(cursor);
        self.anchor = None;
        Ok(())
    }
}

/// The start of the line.
const LINE_START: Position = Position {
    block: NodeId::ROOT,
    index: 0,
};

/// An end of a slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Edge {
    Start,
    End,
}

/// The items of a text that is inserted, which has at most `MAX_INSERT_BYTES`
/// bytes and only characters of the character set.
fn items_of_text(text: &str) -> Result<Vec<Item>, Rejected> {
    if text.len() > MAX_INSERT_BYTES {
        return Err(Rejected::InsertTooLong);
    }
    if let Some(c) = text.chars().find(|&c| !in_character_set(c)) {
        return Err(Rejected::Character(c));
    }
    Ok(text.chars().map(Item::Char).collect())
}

/// The tree of a line that is read from `start`.
fn line_tree(content: &Content, start: Start) -> OperationTree {
    let line = Items::of(content, NodeId::ROOT, content.root_items());
    parse(&line, start)
}

/// The tree of `items`, which are all that stands in `block`. A slot is read
/// from its start symbol.
fn tree_of(content: &Content, block: NodeId, items: &[Item]) -> OperationTree {
    let start = content.start(block).unwrap_or(Start::Input);
    parse(&Items::of(content, block, items), start)
}

/// Whether `content` is within the limits of a line, which count the items of
/// all blocks.
fn check_limits(content: &Content) -> Result<(), Rejected> {
    if content.count() > MAX_ITEMS {
        return Err(Rejected::TooManyItems);
    }
    if most_levels(content) > MAX_PARSE_DEPTH
        && line_tree(content, Start::Input).depth() > MAX_PARSE_DEPTH
    {
        return Err(Rejected::TooDeep);
    }
    Ok(())
}

/// How deep `content` can nest at most: each level takes a template, a left
/// bracket or a minus sign. Most lines have too few of them to be read for their
/// depth.
fn most_levels(content: &Content) -> usize {
    let levels = content
        .all_items()
        .filter(|item| matches!(item, Item::Template(..) | Item::Char('(' | '-')));
    levels.count()
}

/// An immutable capture of a line's content, cursor and selection for local
/// undo and redo.
///
/// Unlike [`Snapshot`], an `EditState` omits the source version. It omits the
/// counter of identities too, which [`EditBuffer::restore`] never sets back:
/// the templates of the state come back with the identities that they had,
/// and the source version goes on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditState {
    content: Content,
    cursor: Position,
    /// An index into the block of the cursor.
    anchor: Option<usize>,
}

impl EditState {
    /// Builds a state of a line of characters from `items`, `cursor` and
    /// optional selection `anchor`.
    ///
    /// Returns `None` when `cursor` lies past `items.len()`, when `anchor`
    /// lies past `items.len()` or equals `cursor` (which would form an empty
    /// selection), or when `items` hold a template: its slots are not given,
    /// and only [`EditBuffer::state`] captures them.
    pub fn new(items: Vec<Item>, cursor: usize, anchor: Option<usize>) -> Option<EditState> {
        if cursor > items.len() {
            return None;
        }
        if let Some(a) = anchor
            && (a > items.len() || a == cursor)
        {
            return None;
        }
        if items.iter().any(|item| matches!(item, Item::Template(..))) {
            return None;
        }
        Some(EditState {
            content: Content::of_root(items),
            cursor: Position {
                index: cursor,
                ..LINE_START
            },
            anchor,
        })
    }

    /// The captured items of the line.
    pub fn items(&self) -> &[Item] {
        self.content.root_items()
    }

    /// The captured cursor.
    pub const fn cursor(&self) -> Position {
        self.cursor
    }

    /// The captured selection, if any.
    pub fn selection(&self) -> Option<Selection> {
        let anchor = Position {
            index: self.anchor?,
            ..self.cursor
        };
        Some(Selection::new(anchor, self.cursor))
    }

    /// The bytes that the state counts as in the limit of an undo history: 64,
    /// and 16 more for each item in any block and 64 more for each template.
    ///
    /// The count follows from the content alone and not from what the state
    /// takes in memory, so the same edits drop the same steps everywhere.
    pub fn bytes(&self) -> usize {
        self.content.bytes()
    }

    /// Whether nothing was selected in this state, no template came or went up
    /// to `after`, and the cursor stayed in its block.
    ///
    /// Of the edits that type or delete one character, those for which this
    /// holds did no more than that, and only they may become one undo step with
    /// those beside them. Inserting a text and clearing the line are steps of
    /// their own, although this can hold for them too.
    pub fn only_types_to(&self, after: &EditState) -> bool {
        self.anchor.is_none()
            && self.cursor.block == after.cursor.block
            && self.content.has_the_templates_of(&after.content)
    }
}

/// An immutable copy of a line's content with the source version it had.
///
/// A snapshot does not borrow its buffer, which goes on changing; the
/// snapshot keeps the items, identities and version of the moment it was
/// taken. A computation receives a snapshot, never the buffer, and its result
/// refers to fragments of the snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    content: Content,
    version: SourceVersion,
}

impl Snapshot {
    /// The identity of the root block.
    pub fn root(&self) -> NodeId {
        NodeId::ROOT
    }

    /// The items of the line, in which a template is one item.
    pub fn items(&self) -> &[Item] {
        self.content.root_items()
    }

    /// The bytes that the line counts as in the limit of a history, by the rule
    /// of [`EditState::bytes`].
    pub fn bytes(&self) -> usize {
        self.content.bytes()
    }

    /// The items of the line with the slots of its templates, as
    /// [`parse`](crate::parse()) reads them.
    pub fn content(&self) -> Items<'_> {
        Items::of(&self.content, self.root(), self.items())
    }

    /// The items of a fragment with the slots of its templates, or `None` when
    /// it does not lie in the snapshot. What is read from them counts the
    /// items of the fragment from its first one.
    pub fn content_of(&self, fragment: Fragment) -> Option<Items<'_>> {
        let items = self.items_of(fragment)?;
        Some(Items::of(&self.content, fragment.block(), items))
    }

    /// The source version when the snapshot was taken.
    pub fn version(&self) -> SourceVersion {
        self.version
    }

    /// Whether the line is complete, incomplete with its holes, or invalid.
    ///
    /// With the feature `call-probes`, which only the command line turns on,
    /// each call records the call probe `kosmo-math-model::completeness` of
    /// `kosmo-testkit`; without it no probe code is compiled.
    pub fn completeness(&self) -> Completeness {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-math-model::completeness");
        parse(&self.content(), Start::Input).completeness()
    }

    /// The tokens of the line in reading order, as the parser reads them
    /// to find holes. Spaces separate tokens and belong to none.
    pub fn tokens(&self) -> Vec<Token> {
        parse::tokens_of(self.root(), self.items())
    }

    /// The whole line as a fragment.
    pub fn line(&self) -> Fragment {
        Fragment::between(self.root(), 0, self.items().len())
    }

    /// The items of a fragment, or `None` when it does not lie in the
    /// snapshot. The fragment must come from this snapshot: a fragment of
    /// another snapshot whose range fits gives that range of this one.
    pub fn items_of(&self, fragment: Fragment) -> Option<&[Item]> {
        self.content.items_of(fragment)
    }

    /// The line that `text` is when each division in it is a fraction, each
    /// power a superscript and each call of `sqrt`, `rootn`, `abs` and
    /// `piecewise` the template of that function, or `None` when `text` is not
    /// complete from the start symbol `start`.
    ///
    /// The slots of a fraction and a superscript hold what the operations work
    /// on, without the pair of brackets around the whole of it and without the
    /// spaces beside the sign. The base of a power keeps its brackets, and so
    /// does an argument, but not the spaces around it. The line has the same
    /// operations as `text`, as
    /// [`same_operations`](OperationTree::same_operations) compares them.
    ///
    /// A text that is too long or has a character outside the character set is
    /// rejected as [`insert_text`](EditBuffer::insert_text) rejects it, and so
    /// is one whose line nests too deep. Only the line counts for that: a
    /// bracket that becomes a slot is a level once.
    pub fn read_templates(text: &str, start: Start) -> Result<Option<Snapshot>, Rejected> {
        let items = items_of_text(text)?;
        let Some(structure) = with_templates(&items, start) else {
            return Ok(None);
        };
        check_limits(structure.content())?;
        Ok(Some(Snapshot {
            content: structure.content().clone(),
            version: SourceVersion::default(),
        }))
    }
}

#[cfg(test)]
mod tests;
