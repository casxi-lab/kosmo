//! The editing buffer of one line, its operations and its snapshots.

use std::fmt;

use crate::linear_text::with_templates;
use crate::parse::{self, parse};
use crate::structure::{Content, Fragment, Item, NodeId, Position, Selection, Structure};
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
            Rejected::NotInSnapshot => write!(f, "the fragment does not lie in the snapshot"),
            Rejected::VersionExhausted => write!(f, "the source version is at its maximum"),
        }
    }
}

impl std::error::Error for Rejected {}

/// The editing buffer of one line of input: the root block, the cursor, the
/// selection and the source version.
///
/// Every edit is checked before it is applied, and a rejected edit changes
/// nothing. An accepted edit that changes the items increases the source
/// version by exactly 1; cursor and selection commands and edits that leave
/// the items as they were do not change it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditBuffer {
    structure: Structure,
    /// The cursor, an index into the root block.
    cursor: usize,
    /// The anchor of the selection; never equal to the cursor.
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
            cursor: 0,
            anchor: None,
            version: SourceVersion::default(),
        }
    }

    /// The identity of the root block, which keeps it for the life of the
    /// buffer.
    pub fn root(&self) -> NodeId {
        self.structure.root()
    }

    /// The items of the line.
    pub fn items(&self) -> &[Item] {
        self.structure.content().root_items()
    }

    /// The cursor.
    pub fn cursor(&self) -> Position {
        self.at(self.cursor)
    }

    /// The selection, if any.
    pub fn selection(&self) -> Option<Selection> {
        self.anchor
            .map(|anchor| Selection::new(self.at(anchor), self.at(self.cursor)))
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
        tree_of(self.structure.content()).completeness()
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
        let len = self.items().len();
        self.cursor = state.cursor.min(len);
        self.anchor = state
            .anchor
            .filter(|&anchor| anchor <= len && anchor != self.cursor);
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
        structure.set_block(self.root(), items.clone());
        let group = parse::needs_grouping(&source)
            && tree_of(structure.content()).needs_operand_at(self.at(at));
        let mut inserted = structure.copy(&snapshot.content, source.items());
        if group {
            inserted.insert(0, Item::Char('('));
            inserted.push(Item::Char(')'));
        }
        self.insert_into(structure, items, at, &inserted)
    }

    /// Deletes the selection, or else the item before the cursor. At the
    /// start of the line without a selection it changes nothing.
    ///
    /// With the feature `call-probes`, which only the command line turns on,
    /// each call records the call probe `kosmo-math-model::edit` of
    /// `kosmo-testkit`; without it no probe code is compiled.
    pub fn delete_backward(&mut self) -> Result<(), Rejected> {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-math-model::edit");
        if self.anchor.is_some() || self.cursor == 0 {
            let (items, at) = self.without_selection();
            return self.commit(self.structure.clone(), items, at);
        }
        let at = self.cursor - 1;
        let mut items = self.items().to_vec();
        if at < items.len() {
            items.remove(at);
        }
        self.commit(self.structure.clone(), items, at)
    }

    /// Deletes the selection, or else the item after the cursor. At the end
    /// of the line without a selection it changes nothing.
    ///
    /// With the feature `call-probes`, which only the command line turns on,
    /// each call records the call probe `kosmo-math-model::edit` of
    /// `kosmo-testkit`; without it no probe code is compiled.
    pub fn delete_forward(&mut self) -> Result<(), Rejected> {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-math-model::edit");
        if self.anchor.is_some() {
            let (items, at) = self.without_selection();
            return self.commit(self.structure.clone(), items, at);
        }
        let mut items = self.items().to_vec();
        if self.cursor < items.len() {
            items.remove(self.cursor);
        }
        self.commit(self.structure.clone(), items, self.cursor)
    }

    /// Moves the cursor one item to the left; with a selection, to its start
    /// instead, ending the selection. At the start of the line without a
    /// selection the cursor stays.
    pub fn move_left(&mut self) {
        self.cursor = match self.selected() {
            Some((start, _)) => start,
            None => self.cursor.saturating_sub(1),
        };
        self.anchor = None;
    }

    /// Moves the cursor one item to the right; with a selection, to its end
    /// instead, ending the selection. At the end of the line without a
    /// selection the cursor stays.
    pub fn move_right(&mut self) {
        self.cursor = match self.selected() {
            Some((_, end)) => end,
            None => (self.cursor + 1).min(self.items().len()),
        };
        self.anchor = None;
    }

    /// Moves the cursor to the start of the line and ends the selection.
    pub fn move_to_start(&mut self) {
        self.cursor = 0;
        self.anchor = None;
    }

    /// Moves the cursor to the end of the line and ends the selection.
    pub fn move_to_end(&mut self) {
        self.cursor = self.items().len();
        self.anchor = None;
    }

    /// Moves the active end of the selection one item to the left; without a
    /// selection, starts one at the cursor. At the start of the line it
    /// changes nothing.
    pub fn extend_left(&mut self) {
        if self.cursor > 0 {
            self.extend_to(self.cursor - 1);
        }
    }

    /// Moves the active end of the selection one item to the right; without
    /// a selection, starts one at the cursor. At the end of the line it
    /// changes nothing.
    pub fn extend_right(&mut self) {
        if self.cursor < self.items().len() {
            self.extend_to(self.cursor + 1);
        }
    }

    /// Selects the whole line: the anchor at its start and the cursor at its
    /// end. An empty line has no selection.
    pub fn select_all(&mut self) {
        let end = self.items().len();
        self.anchor = (end > 0).then_some(0);
        self.cursor = end;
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
        self.commit(self.structure.clone(), Vec::new(), 0)
    }

    fn at(&self, index: usize) -> Position {
        Position {
            block: self.root(),
            index,
        }
    }

    /// The selected item range, if any.
    fn selected(&self) -> Option<(usize, usize)> {
        self.anchor
            .map(|anchor| (anchor.min(self.cursor), anchor.max(self.cursor)))
    }

    /// The items with the selection removed, and the place where it was or,
    /// without a selection, the cursor.
    fn without_selection(&self) -> (Vec<Item>, usize) {
        let mut items = self.items().to_vec();
        match self.selected() {
            Some((start, end)) => {
                if end <= items.len() {
                    items.drain(start..end);
                }
                (items, start)
            }
            None => (items, self.cursor),
        }
    }

    fn extend_to(&mut self, index: usize) {
        let anchor = self.anchor.unwrap_or(self.cursor);
        self.cursor = index;
        self.anchor = (anchor != index).then_some(anchor);
    }

    fn replace_selection(&mut self, inserted: &[Item]) -> Result<(), Rejected> {
        let (items, at) = self.without_selection();
        self.insert_into(self.structure.clone(), items, at, inserted)
    }

    /// Inserts `inserted`, whose templates `structure` has, into `items`.
    fn insert_into(
        &mut self,
        structure: Structure,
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
        self.commit(structure, items, at + inserted.len())
    }

    /// Makes `items` the content of the line, with the cursor at `cursor` and
    /// no selection, after checking the limits. `structure` is that of the
    /// buffer with the templates that are new in `items`. When the content is
    /// the same as before only the cursor and the selection change.
    fn commit(
        &mut self,
        mut structure: Structure,
        items: Vec<Item>,
        cursor: usize,
    ) -> Result<(), Rejected> {
        structure.set_block(structure.root(), items);
        structure.prune();
        if structure.content() != self.structure.content() {
            check_limits(structure.content())?;
            self.version = self.version.next().ok_or(Rejected::VersionExhausted)?;
            self.structure = structure;
        }
        self.cursor = cursor.min(self.items().len());
        self.anchor = None;
        Ok(())
    }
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

/// The tree of a line.
fn tree_of(content: &Content) -> OperationTree {
    let line = Items::of(content, NodeId::ROOT, content.root_items());
    parse(&line, Start::Input)
}

/// Whether `content` is within the limits of a line, which count the items of
/// all blocks.
fn check_limits(content: &Content) -> Result<(), Rejected> {
    if content.count() > MAX_ITEMS {
        return Err(Rejected::TooManyItems);
    }
    if tree_of(content).depth() > MAX_PARSE_DEPTH {
        return Err(Rejected::TooDeep);
    }
    Ok(())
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
    cursor: usize,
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
            cursor,
            anchor,
        })
    }

    /// The captured items of the line.
    pub fn items(&self) -> &[Item] {
        self.content.root_items()
    }

    /// The captured cursor index in the root block.
    pub const fn cursor_index(&self) -> usize {
        self.cursor
    }

    /// The captured selection anchor index in the root block, if any.
    pub const fn anchor_index(&self) -> Option<usize> {
        self.anchor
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

    /// The line that `text` is when each division in it is a fraction and each
    /// power a superscript, or `None` when `text` is not complete from the
    /// start symbol `start`.
    ///
    /// The slots hold what the operations work on, without the pair of
    /// brackets around the whole of it and without the spaces beside the sign.
    /// The base of a power keeps its brackets. The line has the same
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
