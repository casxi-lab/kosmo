//! Single-line editable text model with grapheme-boundary caret/selection
//! invariants and local undo/redo.
//!
//! [`TextModel`] is generic over [`TextBuffer`] (default [`StringBuffer`]) and
//! [`GraphemeSegmenter`] (default [`IcuGraphemeSegmenter`]), so all editing
//! logic programs solely against the traits while keeping the storage and
//! segmentation strategies replaceable.
//!
//! Single-line invariants:
//! - Caret and selection endpoints (`anchor` and `focus`) are UTF-8 byte
//!   offsets that always lie on grapheme cluster boundaries in `0..=len()`.
//! - Inserting or setting text strips line-break characters (`U+000A`,
//!   `U+000B`, `U+000C`, `U+000D`, `U+0085`, `U+2028`, `U+2029`) while keeping
//!   horizontal tab (`U+0009`) and all other scalar values.
//! - Local undo and redo delegate strictly to [`UndoStack`], preserving its
//!   time-window grouping, explicit group boundaries, capacity bound, and
//!   redo-tail truncation.

use std::borrow::Cow;
use std::ops::Range;

use kosmo_text::{
    GraphemeSegmenter, IcuGraphemeSegmenter, StringBuffer, TextBuffer, TextBufferError,
};
use kosmo_types::MonoTime;

use crate::meter::Reading;
use crate::undo::{DEFAULT_UNDO_BYTES, EditKind, UndoOutcome, UndoStack};

/// Returns whether `ch` is a line-break character stripped by single-line text
/// editing (`U+000A`, `U+000B`, `U+000C`, `U+000D`, `U+0085`, `U+2028`, or
/// `U+2029`).
///
/// Horizontal tab (`U+0009`) is not a line break and returns `false`.
pub const fn is_line_break_char(ch: char) -> bool {
    matches!(
        ch,
        '\u{000A}' | '\u{000B}' | '\u{000C}' | '\u{000D}' | '\u{0085}' | '\u{2028}' | '\u{2029}'
    )
}

/// Removes single-line forbidden line-break characters from `text`, keeping
/// `U+0009` and all other Unicode scalar values intact.
pub fn filter_single_line(text: &str) -> String {
    text.chars().filter(|&ch| !is_line_break_char(ch)).collect()
}

/// UTF-8 byte-offset selection endpoints on grapheme cluster boundaries.
///
/// `anchor` marks where the selection began and `focus` is the active caret
/// endpoint. When `anchor == focus`, the selection is empty (collapsed at the
/// caret).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct TextSelection {
    /// Selection anchor byte offset.
    pub anchor: usize,
    /// Active caret / selection focus byte offset.
    pub focus: usize,
}

impl TextSelection {
    /// Creates a selection with explicit `anchor` and `focus` byte offsets.
    pub const fn new(anchor: usize, focus: usize) -> TextSelection {
        TextSelection { anchor, focus }
    }

    /// Creates a collapsed (empty) selection at `byte_offset`.
    pub const fn collapsed(byte_offset: usize) -> TextSelection {
        TextSelection {
            anchor: byte_offset,
            focus: byte_offset,
        }
    }

    /// Whether the selection is empty (`anchor == focus`).
    pub const fn is_empty(self) -> bool {
        self.anchor == self.focus
    }

    /// The smaller endpoint byte offset.
    pub const fn start(self) -> usize {
        if self.anchor <= self.focus {
            self.anchor
        } else {
            self.focus
        }
    }

    /// The larger endpoint byte offset.
    pub const fn end(self) -> usize {
        if self.anchor >= self.focus {
            self.anchor
        } else {
            self.focus
        }
    }

    /// The ordered byte range `self.start()..self.end()`.
    pub const fn range(self) -> Range<usize> {
        self.start()..self.end()
    }

    /// Length of the selected range in UTF-8 bytes.
    pub const fn len(self) -> usize {
        self.end() - self.start()
    }
}

/// State snapshot recorded inside [`UndoStack`] for a [`TextModel`].
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct TextSnapshot {
    text: String,
    selection: TextSelection,
}

/// What a snapshot counts in an undo history beside its text.
const SNAPSHOT_BYTES: usize = 64;
const _: () = assert!(size_of::<TextSnapshot>() <= SNAPSHOT_BYTES);

impl TextSnapshot {
    /// Stored UTF-8 text of the snapshot.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Stored selection endpoints of the snapshot.
    pub const fn selection(&self) -> TextSelection {
        self.selection
    }

    /// The bytes that the snapshot counts in an undo history: 64 and those of
    /// its text.
    pub fn bytes(&self) -> usize {
        SNAPSHOT_BYTES + self.text.len()
    }
}

/// `stack` with the byte limit of the undo history of a text.
fn with_byte_limit(stack: UndoStack<TextSnapshot>) -> UndoStack<TextSnapshot> {
    stack.with_byte_limit(DEFAULT_UNDO_BYTES, TextSnapshot::bytes)
}

/// Monotonic content version of a [`TextModel`].
///
/// Starts at `0`, increments by `1` strictly when the stored text changes
/// (edits, programmatic replacement, undo, or redo that alters the text), and
/// never changes on caret or selection movement.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TextVersion(u64);

impl TextVersion {
    /// Returns the numeric version counter.
    pub const fn get(self) -> u64 {
        self.0
    }

    const fn bump(&mut self) {
        self.0 = self.0.saturating_add(1);
    }
}

/// Single-line editable text model generic over [`TextBuffer`] and
/// [`GraphemeSegmenter`].
#[derive(Clone, Debug)]
pub struct TextModel<B: TextBuffer = StringBuffer, G: GraphemeSegmenter = IcuGraphemeSegmenter> {
    buffer: B,
    segmenter: G,
    selection: TextSelection,
    version: TextVersion,
    undo: UndoStack<TextSnapshot>,
}

impl<B: TextBuffer + Default, G: GraphemeSegmenter + Default> Default for TextModel<B, G> {
    fn default() -> Self {
        Self::new()
    }
}

impl<B: TextBuffer, G: GraphemeSegmenter> TextModel<B, G> {
    /// Creates an empty text model using the default buffer and segmenter.
    pub fn new() -> TextModel<B, G>
    where
        B: Default,
        G: Default,
    {
        Self::with_parts(B::default(), G::default())
    }

    /// Creates a text model from an explicit buffer and segmenter.
    ///
    /// Any forbidden single-line break characters already present in `buffer`
    /// are stripped so the single-line invariant holds from construction, and
    /// the caret is placed at the end of the text.
    pub fn with_parts(mut buffer: B, segmenter: G) -> TextModel<B, G> {
        let needs_filter = buffer.text().chars().any(is_line_break_char);
        if needs_filter {
            let filtered = filter_single_line(&buffer.text());
            buffer.set_text(&filtered);
        }
        let end = buffer.len();
        TextModel {
            buffer,
            segmenter,
            selection: TextSelection::collapsed(end),
            version: TextVersion::default(),
            undo: with_byte_limit(UndoStack::new()),
        }
    }

    /// Creates a text model using `buffer` and the default segmenter.
    pub fn with_buffer(buffer: B) -> TextModel<B, G>
    where
        G: Default,
    {
        Self::with_parts(buffer, G::default())
    }

    /// Creates a text model using the default buffer and `segmenter`.
    pub fn with_segmenter(segmenter: G) -> TextModel<B, G>
    where
        B: Default,
    {
        Self::with_parts(B::default(), segmenter)
    }

    /// Replaces the local undo stack capacity, returning `None` if `capacity == 0`.
    pub fn with_undo_capacity(mut self, capacity: usize) -> Option<TextModel<B, G>> {
        let window_ns = self.undo.group_window_ns();
        let stack = UndoStack::with_capacity(capacity)?.with_group_window(window_ns);
        self.undo = with_byte_limit(stack);
        Some(self)
    }

    /// Configures the local undo time-grouping window in nanoseconds.
    pub fn with_undo_group_window(mut self, window_ns: u64) -> TextModel<B, G> {
        self.undo = self.undo.with_group_window(window_ns);
        self
    }

    /// Returns the stored text.
    pub fn text(&self) -> Cow<'_, str> {
        self.buffer.text()
    }

    /// Total length of the stored UTF-8 text in bytes.
    pub fn len(&self) -> usize {
        self.buffer.len()
    }

    /// Whether the text is empty.
    pub fn is_empty(&self) -> bool {
        self.buffer.is_empty()
    }

    /// Shared reference to the underlying text buffer.
    pub fn buffer(&self) -> &B {
        &self.buffer
    }

    /// Shared reference to the underlying grapheme segmenter.
    pub fn segmenter(&self) -> &G {
        &self.segmenter
    }

    /// Current monotonic content version (bumps only when text mutates).
    pub const fn version(&self) -> TextVersion {
        self.version
    }

    /// Current caret byte offset (`self.selection().focus`).
    pub const fn caret(&self) -> usize {
        self.selection.focus
    }

    /// Current selection anchor byte offset.
    pub const fn anchor(&self) -> usize {
        self.selection.anchor
    }

    /// Current selection focus byte offset (equal to [`TextModel::caret`]).
    pub const fn focus(&self) -> usize {
        self.selection.focus
    }

    /// Current selection endpoints.
    pub const fn selection(&self) -> TextSelection {
        self.selection
    }

    /// Ordered byte range of the current selection.
    pub const fn selected_range(&self) -> Range<usize> {
        self.selection.range()
    }

    /// Whether a non-empty range is currently selected.
    pub const fn has_selection(&self) -> bool {
        !self.selection.is_empty()
    }

    /// Returns the currently selected substring (empty when no range is selected).
    pub fn selected_text(&self) -> Cow<'_, str> {
        self.buffer
            .slice(self.selection.range())
            .unwrap_or(Cow::Borrowed(""))
    }

    /// Converts a UTF-8 byte offset to its grapheme cluster index.
    ///
    /// Non-boundary offsets snap to the preceding grapheme boundary and
    /// out-of-range offsets clamp to the end. Never panics.
    pub fn byte_to_grapheme(&self, byte_offset: usize) -> usize {
        let full = self.buffer.text();
        self.segmenter.byte_to_grapheme(&full, byte_offset)
    }

    /// Converts a grapheme cluster index to its UTF-8 byte offset.
    ///
    /// Out-of-range indices clamp to `self.len()`. Never panics.
    pub fn grapheme_to_byte(&self, grapheme_index: usize) -> usize {
        let full = self.buffer.text();
        self.segmenter.grapheme_to_byte(&full, grapheme_index)
    }

    /// Number of grapheme clusters in the current text.
    pub fn grapheme_count(&self) -> usize {
        let full = self.buffer.text();
        self.segmenter.grapheme_count(&full)
    }

    /// All grapheme cluster boundary byte offsets in strictly ascending order.
    pub fn grapheme_boundaries(&self) -> Vec<usize> {
        let full = self.buffer.text();
        self.segmenter.boundaries(&full)
    }

    /// Byte lengths of each grapheme cluster in logical order.
    pub fn grapheme_byte_lengths(&self) -> Vec<usize> {
        let full = self.buffer.text();
        self.segmenter.grapheme_byte_lengths(&full)
    }

    /// Caret position as a grapheme cluster index.
    pub fn caret_grapheme(&self) -> usize {
        self.byte_to_grapheme(self.selection.focus)
    }

    /// Selection `(anchor, focus)` as grapheme cluster indices.
    pub fn selection_graphemes(&self) -> (usize, usize) {
        let full = self.buffer.text();
        (
            self.segmenter
                .byte_to_grapheme(&full, self.selection.anchor),
            self.segmenter.byte_to_grapheme(&full, self.selection.focus),
        )
    }

    /// Captures a snapshot of the current text and selection.
    pub fn snapshot(&self) -> TextSnapshot {
        TextSnapshot {
            text: self.buffer.text().into_owned(),
            selection: self.selection,
        }
    }

    /// The steps that can be undone or made again and the bytes that they
    /// count, with their bounds.
    pub fn undo_reading(&self) -> Reading {
        Reading::of_steps(&self.undo)
    }

    /// Number of steps currently available to undo.
    pub fn undo_len(&self) -> usize {
        self.undo.undo_len()
    }

    /// Number of steps currently available to redo.
    pub fn redo_len(&self) -> usize {
        self.undo.redo_len()
    }

    /// Whether at least one edit can be undone.
    pub fn can_undo(&self) -> bool {
        self.undo.can_undo()
    }

    /// Whether at least one edit can be redone.
    pub fn can_redo(&self) -> bool {
        self.undo.can_redo()
    }

    /// Whether the active undo group is currently open for time-window merging.
    pub const fn is_group_open(&self) -> bool {
        self.undo.is_group_open()
    }

    /// Closes the active undo group so the next content-changing edit starts a
    /// new undo step.
    pub fn close_group(&mut self) {
        self.undo.close_group();
    }

    /// Handles focus loss by closing the active undo group.
    pub fn focus_out(&mut self) {
        self.undo.close_group();
    }

    /// Marks a commit boundary (such as submission) and clears local undo/redo
    /// history.
    pub fn commit(&mut self) {
        self.undo.commit();
    }

    /// Replaces the entire text programmatically, stripping single-line line
    /// breaks, moving the caret to the end, and resetting local undo/redo
    /// history.
    pub fn set_text(&mut self, text: &str) {
        let filtered = filter_single_line(text);
        if self.buffer.text().as_ref() != filtered.as_str() {
            self.buffer.set_text(&filtered);
            self.version.bump();
        }
        self.selection = TextSelection::collapsed(self.buffer.len());
        self.undo.commit();
    }

    /// Inserts `text` at the caret (or replaces the active selection if
    /// non-empty) at monotonic clock reading `time`.
    ///
    /// Forbidden single-line break characters are dropped before insertion;
    /// `U+0009` is kept. If nothing remains to insert, returns `false` without
    /// changing text, selection, or undo history.
    ///
    /// Single-grapheme insertions with an empty selection record
    /// [`EditKind::InsertChar`] so consecutive typing within the grouping
    /// window merges; multi-grapheme insertions and selection replacements
    /// record [`EditKind::Atomic`].
    pub fn insert(&mut self, text: &str, time: MonoTime) -> bool {
        let filtered = filter_single_line(text);
        if filtered.is_empty() {
            return false;
        }
        let before = self.snapshot();
        let had_selection = !self.selection.is_empty();
        let range = self.selection.range();
        if self.buffer.replace_range(range.clone(), &filtered).is_err() {
            return false;
        }
        let raw_caret = range.start.saturating_add(filtered.len());
        let caret = {
            let full = self.buffer.text();
            if self.segmenter.is_boundary(&full, raw_caret) {
                raw_caret
            } else {
                self.segmenter.next_boundary(&full, raw_caret)
            }
        };
        self.selection = TextSelection::collapsed(caret);
        let after = self.snapshot();
        if before.text == after.text {
            self.undo.close_group();
            return false;
        }
        self.version.bump();
        let kind = if !had_selection && self.segmenter.grapheme_count(&filtered) == 1 {
            EditKind::InsertChar
        } else {
            EditKind::Atomic
        };
        self.undo.record(before, after, kind, time);
        true
    }

    /// Fallible version of [`Self::replace_selection`]: replaces the current
    /// selection (or inserts at the caret when empty) with `text` as an atomic
    /// undo step, closing any open undo group.
    ///
    /// Forbidden single-line break characters (`U+000A`–`U+000D`, `U+0085`,
    /// `U+2028`, `U+2029`) are dropped before replacement. Returns
    /// `Err(err)` when the underlying [`TextBuffer`] rejects the replacement
    /// (still closing any open undo group), or `Ok(false)` when both the
    /// selection and filtered replacement are empty or unchanged.
    pub fn try_replace_selection(
        &mut self,
        text: &str,
        time: MonoTime,
    ) -> Result<bool, TextBufferError> {
        let filtered = filter_single_line(text);
        let range = self.selection.range();
        if range.is_empty() && filtered.is_empty() {
            self.undo.close_group();
            return Ok(false);
        }
        let before = self.snapshot();
        if let Err(err) = self.buffer.replace_range(range.clone(), &filtered) {
            self.undo.close_group();
            return Err(err);
        }
        let raw_caret = range.start.saturating_add(filtered.len());
        let caret = {
            let full = self.buffer.text();
            if self.segmenter.is_boundary(&full, raw_caret) {
                raw_caret
            } else {
                self.segmenter.next_boundary(&full, raw_caret)
            }
        };
        self.selection = TextSelection::collapsed(caret);
        let after = self.snapshot();
        if before.text == after.text {
            self.undo.close_group();
            return Ok(false);
        }
        self.version.bump();
        self.undo.record(before, after, EditKind::Atomic, time);
        Ok(true)
    }

    /// Replaces the current selection (or inserts at the caret when empty)
    /// with `text` as an atomic undo step, closing any open undo group.
    ///
    /// Forbidden single-line break characters are dropped before replacement.
    /// Returns `false` if both the selection and the filtered replacement are
    /// empty, or if the underlying buffer rejects the replacement (still
    /// closing any open undo group).
    pub fn replace_selection(&mut self, text: &str, time: MonoTime) -> bool {
        self.try_replace_selection(text, time).unwrap_or(false)
    }

    /// Deletes the active selection, or the grapheme cluster immediately
    /// preceding the caret when no selection is active.
    pub fn delete_backward(&mut self, time: MonoTime) -> bool {
        if !self.selection.is_empty() {
            return self.delete_active_selection(time);
        }
        if self.selection.focus == 0 {
            return false;
        }
        let prev = {
            let full = self.buffer.text();
            self.segmenter.prev_boundary(&full, self.selection.focus)
        };
        if prev == self.selection.focus {
            return false;
        }
        let before = self.snapshot();
        if self
            .buffer
            .replace_range(prev..self.selection.focus, "")
            .is_err()
        {
            return false;
        }
        let caret = {
            let full = self.buffer.text();
            self.segmenter.floor_boundary(&full, prev)
        };
        self.selection = TextSelection::collapsed(caret);
        let after = self.snapshot();
        if before.text != after.text {
            self.version.bump();
        }
        self.undo
            .record(before, after, EditKind::DeleteBackward, time);
        true
    }

    /// Deletes the active selection, or the grapheme cluster immediately
    /// following the caret when no selection is active.
    pub fn delete_forward(&mut self, time: MonoTime) -> bool {
        if !self.selection.is_empty() {
            return self.delete_active_selection(time);
        }
        if self.selection.focus >= self.buffer.len() {
            return false;
        }
        let next = {
            let full = self.buffer.text();
            self.segmenter.next_boundary(&full, self.selection.focus)
        };
        if next == self.selection.focus {
            return false;
        }
        let before = self.snapshot();
        if self
            .buffer
            .replace_range(self.selection.focus..next, "")
            .is_err()
        {
            return false;
        }
        let caret = {
            let full = self.buffer.text();
            self.segmenter.floor_boundary(&full, self.selection.focus)
        };
        self.selection = TextSelection::collapsed(caret);
        let after = self.snapshot();
        if before.text != after.text {
            self.version.bump();
        }
        self.undo
            .record(before, after, EditKind::DeleteForward, time);
        true
    }

    /// Clears all text as an atomic undoable step at `time`.
    ///
    /// Returns `false` if the text was already empty (still closing any open
    /// undo group).
    pub fn clear(&mut self, time: MonoTime) -> bool {
        if self.buffer.is_empty() {
            self.undo.close_group();
            return false;
        }
        let before = self.snapshot();
        self.buffer.clear();
        self.selection = TextSelection::collapsed(0);
        let after = self.snapshot();
        if before.text != after.text {
            self.version.bump();
        }
        self.undo.record(before, after, EditKind::Atomic, time);
        true
    }

    /// Moves the caret one grapheme cluster left, or collapses a non-empty
    /// selection to its start. Closes the active undo group.
    pub fn move_left(&mut self) {
        self.undo.close_group();
        if !self.selection.is_empty() {
            self.selection = TextSelection::collapsed(self.selection.start());
            return;
        }
        let prev = {
            let full = self.buffer.text();
            self.segmenter.prev_boundary(&full, self.selection.focus)
        };
        self.selection = TextSelection::collapsed(prev);
    }

    /// Moves the caret one grapheme cluster right, or collapses a non-empty
    /// selection to its end. Closes the active undo group.
    pub fn move_right(&mut self) {
        self.undo.close_group();
        if !self.selection.is_empty() {
            self.selection = TextSelection::collapsed(self.selection.end());
            return;
        }
        let next = {
            let full = self.buffer.text();
            self.segmenter.next_boundary(&full, self.selection.focus)
        };
        self.selection = TextSelection::collapsed(next);
    }

    /// Moves the caret to the start of the text (`0`), clearing any selection.
    /// Closes the active undo group.
    pub fn move_home(&mut self) {
        self.undo.close_group();
        self.selection = TextSelection::collapsed(0);
    }

    /// Moves the caret to the end of the text (`self.len()`), clearing any
    /// selection. Closes the active undo group.
    pub fn move_end(&mut self) {
        self.undo.close_group();
        self.selection = TextSelection::collapsed(self.buffer.len());
    }

    /// Extends or shrinks the selection one grapheme cluster left by moving
    /// `focus` while preserving `anchor`. Closes the active undo group.
    pub fn extend_selection_left(&mut self) {
        self.undo.close_group();
        let prev = {
            let full = self.buffer.text();
            self.segmenter.prev_boundary(&full, self.selection.focus)
        };
        self.selection.focus = prev;
    }

    /// Extends or shrinks the selection one grapheme cluster right by moving
    /// `focus` while preserving `anchor`. Closes the active undo group.
    pub fn extend_selection_right(&mut self) {
        self.undo.close_group();
        let next = {
            let full = self.buffer.text();
            self.segmenter.next_boundary(&full, self.selection.focus)
        };
        self.selection.focus = next;
    }

    /// Extends the selection to the start of the text (`0`) while preserving
    /// `anchor`. Closes the active undo group.
    pub fn extend_selection_home(&mut self) {
        self.undo.close_group();
        self.selection.focus = 0;
    }

    /// Extends the selection to the end of the text (`self.len()`) while
    /// preserving `anchor`. Closes the active undo group.
    pub fn extend_selection_end(&mut self) {
        self.undo.close_group();
        self.selection.focus = self.buffer.len();
    }

    /// Selects the entire text (`anchor = 0`, `focus = self.len()`). Closes
    /// the active undo group.
    pub fn select_all(&mut self) {
        self.undo.close_group();
        self.selection = TextSelection::new(0, self.buffer.len());
    }

    /// Places a collapsed caret at `byte_offset`, snapping non-boundary
    /// offsets to the preceding grapheme boundary. Closes the active undo
    /// group.
    pub fn set_caret(&mut self, byte_offset: usize) {
        self.undo.close_group();
        let snapped = {
            let full = self.buffer.text();
            self.segmenter.floor_boundary(&full, byte_offset)
        };
        self.selection = TextSelection::collapsed(snapped);
    }

    /// Sets selection endpoints `(anchor, focus)`, snapping non-boundary
    /// offsets to their preceding grapheme boundaries. Closes the active undo
    /// group.
    pub fn set_selection(&mut self, anchor: usize, focus: usize) {
        self.undo.close_group();
        let (snapped_anchor, snapped_focus) = {
            let full = self.buffer.text();
            (
                self.segmenter.floor_boundary(&full, anchor),
                self.segmenter.floor_boundary(&full, focus),
            )
        };
        self.selection = TextSelection::new(snapped_anchor, snapped_focus);
    }

    /// Undoes the most recent edit group through [`UndoStack::undo`].
    pub fn undo(&mut self) -> UndoOutcome {
        let buffer = &mut self.buffer;
        let selection = &mut self.selection;
        let version = &mut self.version;
        match self
            .undo
            .undo(|snapshot| -> Result<(), core::convert::Infallible> {
                if buffer.text().as_ref() != snapshot.text.as_str() {
                    buffer.set_text(&snapshot.text);
                    version.bump();
                }
                *selection = snapshot.selection;
                Ok(())
            }) {
            Ok(outcome) => outcome,
            Err(never) => match never {},
        }
    }

    /// Redoes the most recently undone edit group through [`UndoStack::redo`].
    pub fn redo(&mut self) -> UndoOutcome {
        let buffer = &mut self.buffer;
        let selection = &mut self.selection;
        let version = &mut self.version;
        match self
            .undo
            .redo(|snapshot| -> Result<(), core::convert::Infallible> {
                if buffer.text().as_ref() != snapshot.text.as_str() {
                    buffer.set_text(&snapshot.text);
                    version.bump();
                }
                *selection = snapshot.selection;
                Ok(())
            }) {
            Ok(outcome) => outcome,
            Err(never) => match never {},
        }
    }

    fn delete_active_selection(&mut self, time: MonoTime) -> bool {
        let before = self.snapshot();
        let range = self.selection.range();
        if self.buffer.replace_range(range.clone(), "").is_err() {
            return false;
        }
        let caret = {
            let full = self.buffer.text();
            self.segmenter.floor_boundary(&full, range.start)
        };
        self.selection = TextSelection::collapsed(caret);
        let after = self.snapshot();
        if before.text != after.text {
            self.version.bump();
        }
        self.undo.record(before, after, EditKind::Atomic, time);
        true
    }
}
