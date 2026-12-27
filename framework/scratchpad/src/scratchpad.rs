//! The Scratchpad: its current line, versions, submissions, deliveries
//! and reuse.

use core::ops::Range;

use kosmo_jobs::{
    Limits, MAX_LIVE_JOBS, Operation, SessionId, Submission, Terminal, TerminalState,
};
use kosmo_math_kalyx::{LineNotConverted, OperandRole, RequestLines};
use kosmo_math_model::version::{ContextVersion, SettingsVersion, Versions, judge};
use kosmo_math_model::{
    EditBuffer, EditState, Fragment, Insertion, Position, Rejected, Snapshot, Start,
};
use kosmo_types::MonoTime;
use kosmo_ui::{DEFAULT_UNDO_BYTES, EditKind, Reading, UndoOutcome, UndoStack};

use crate::back::{
    Back, BackColumn, BackInput, BackState, Cause, NoValue, NotAsked, Running, Wanted,
};
use crate::group::{GroupId, GroupRequest, Members, Prepared};
use crate::history::{
    Column, Delivery, Destination, Entry, NotAccepted, NotPrepared, Outcome, Pending,
};
use crate::open::{CancelTarget, OpenGroups};
use crate::removed::{Change, Removed};
use crate::reuse::{NotReused, Part, read_result};
use crate::{MAX_HISTORY_BYTES, MAX_HISTORY_ENTRIES, MAX_VARIABLE_BYTES};

/// The Scratchpad: the current line, the region's versions and latest
/// accepted submission, the history and the discard count.
///
/// The current line is an [`EditBuffer`], which [`line`](Scratchpad::line)
/// shows; every editing operation goes through the Scratchpad, which passes
/// it on unchanged, so the source version starts at 0 and only increases.
/// The context and settings versions are fixed when the Scratchpad is
/// built: no operation changes the context, and kalyx 0.2.0 has no
/// settings.
///
/// The history holds the entries of accepted submissions in the order of
/// acceptance, oldest first, each found by the identity of its group, which
/// is that of its first job. Job identities count up within one job layer,
/// so the entries of one Scratchpad belong to the jobs of one job layer; a
/// frontend that builds a new job layer builds a new Scratchpad with it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scratchpad {
    line: EditBuffer,
    undo: UndoStack<EditState>,
    context: ContextVersion,
    settings: SettingsVersion,
    latest: Option<Members>,
    /// The number of the last job that was accepted, of a group or of a
    /// back-computation, or 0.
    last: u64,
    /// The groups with a job that has not ended, also those whose entry has
    /// gone.
    open: OpenGroups,
    back: Back,
    /// The jobs that hold a place only until the backend has reported them.
    unreported: usize,
    /// Oldest first.
    history: Vec<Entry>,
    removed: Removed,
    /// The most entries of the history and the deleted ones together.
    capacity: usize,
    /// The most bytes that they count together.
    most_bytes: usize,
    /// The newest entry that was evicted.
    evicted: Option<GroupId>,
    discarded: u64,
}

impl Default for Scratchpad {
    fn default() -> Scratchpad {
        Scratchpad {
            line: EditBuffer::default(),
            undo: with_byte_limit(UndoStack::new()),
            context: ContextVersion::default(),
            settings: SettingsVersion::default(),
            latest: None,
            last: 0,
            open: OpenGroups::default(),
            back: Back::default(),
            unreported: 0,
            history: Vec::new(),
            removed: Removed::default(),
            capacity: MAX_HISTORY_ENTRIES,
            most_bytes: MAX_HISTORY_BYTES,
            evicted: None,
            discarded: 0,
        }
    }
}

/// `stack` with the byte limit of the undo history of a line.
fn with_byte_limit(stack: UndoStack<EditState>) -> UndoStack<EditState> {
    stack.with_byte_limit(DEFAULT_UNDO_BYTES, EditState::bytes)
}

impl Scratchpad {
    /// An empty Scratchpad: an empty line at source version 0, context and
    /// settings version 0, no submission and an empty history.
    pub fn new() -> Scratchpad {
        Scratchpad::default()
    }

    /// An empty Scratchpad with the context version `context` and the
    /// settings version `settings`, which no operation changes afterwards.
    /// Outside tests both are 0, as [`Scratchpad::new`] has them.
    pub fn with_versions(context: ContextVersion, settings: SettingsVersion) -> Scratchpad {
        Scratchpad {
            context,
            settings,
            ..Scratchpad::default()
        }
    }

    /// Sets the maximum depth of the local undo stack, returning `None`
    /// when `capacity == 0`. The limit of its bytes stays.
    pub fn with_undo_capacity(mut self, capacity: usize) -> Option<Scratchpad> {
        self.undo = with_byte_limit(UndoStack::with_capacity(capacity)?);
        Some(self)
    }

    /// Sets the most entries of the history, those that were deleted and can
    /// come back included, returning `None` when `capacity == 0`. Outside
    /// tests it is [`MAX_HISTORY_ENTRIES`], as [`Scratchpad::new`] has it.
    pub fn with_history_capacity(mut self, capacity: usize) -> Option<Scratchpad> {
        self.capacity = capacity;
        (capacity > 0).then_some(self)
    }

    /// Sets the most bytes that the entries of the history count together, those
    /// that were deleted and can come back included. Outside tests it is
    /// [`MAX_HISTORY_BYTES`], as [`Scratchpad::new`] has it.
    pub fn with_history_byte_limit(mut self, bytes: usize) -> Scratchpad {
        self.most_bytes = bytes;
        self
    }

    /// The current line. It can be read and copied, but only the editing
    /// operations of the Scratchpad change it.
    pub const fn line(&self) -> &EditBuffer {
        &self.line
    }

    /// Whether [`undo`](Scratchpad::undo) has something to undo.
    pub fn can_undo(&self) -> bool {
        self.next_undo().is_some()
    }

    /// Whether [`redo`](Scratchpad::redo) has something to redo.
    pub fn can_redo(&self) -> bool {
        self.next_redo().is_some()
    }

    /// What the next [`undo`](Scratchpad::undo) takes back.
    pub fn next_undo(&self) -> Option<Change> {
        if self.undo.can_undo() {
            Some(Change::Edit)
        } else {
            self.removed.next_undo()
        }
    }

    /// What the next [`redo`](Scratchpad::redo) makes again.
    pub fn next_redo(&self) -> Option<Change> {
        let edit = self.undo.can_redo().then_some(Change::Edit);
        self.removed.next_redo().or(edit)
    }

    /// The number of the edit of the current line that the next
    /// [`undo`](Scratchpad::undo) takes back, as
    /// [`UndoStack::next_undo_step`] gives it, or `None` when that is no edit.
    pub fn next_undo_step(&self) -> Option<u64> {
        self.undo.next_undo_step()
    }

    /// The number of the edit of the current line that the next
    /// [`redo`](Scratchpad::redo) makes again, or `None` when that is no edit.
    pub fn next_redo_step(&self) -> Option<u64> {
        let is_edit = self.next_redo() == Some(Change::Edit);
        self.undo.next_redo_step().filter(|_| is_edit)
    }

    /// The number of edits of the current line that can be undone.
    pub fn undo_len(&self) -> usize {
        self.undo.undo_len()
    }

    /// The number of edits of the current line that can be redone.
    pub fn redo_len(&self) -> usize {
        self.undo.redo_len()
    }

    /// The most edits of the current line that can be undone.
    pub const fn undo_capacity(&self) -> usize {
        self.undo.capacity()
    }

    /// The edits of the current line that can be undone or made again and the
    /// bytes that they count, with their bounds.
    pub fn undo_reading(&self) -> Reading {
        Reading::of_steps(&self.undo)
    }

    /// The entries of the history, with the deleted ones that can still come
    /// back, and the bytes that they count, with their bounds.
    pub fn history_reading(&self) -> Reading {
        let entries = || self.history.iter().chain(self.removed.entries());
        Reading {
            entries: entries().count(),
            bytes: entries().map(Entry::bytes).sum(),
            most_entries: self.capacity,
            most_bytes: self.most_bytes,
        }
    }

    /// Whether the active undo group is currently open for time-window merging.
    pub const fn is_undo_group_open(&self) -> bool {
        self.undo.is_group_open()
    }

    /// Closes the active undo grouping window (for example on focus loss or
    /// an explicit boundary) so the next edit opens a fresh undo step.
    pub fn close_undo_group(&mut self) {
        self.undo.close_group();
    }

    /// Undoes the most recent edit of the current line, or, when the line has
    /// none left, the latest deletion of an entry or of the whole history.
    /// [`next_undo`](Scratchpad::next_undo) says which it will be.
    ///
    /// Restoring a different line content increases the source version by
    /// exactly 1 and leaves the history unchanged. Undoing a deletion leaves the
    /// line and the versions unchanged; each entry comes back to its place with
    /// its identity, its versions and its results, those that arrived in the
    /// meantime included. An entry that was evicted in the meantime does not
    /// come back. When there is nothing to undo, returns
    /// `Ok(UndoOutcome::Empty)` and changes nothing.
    ///
    /// With the feature `call-probes`, which only the command line turns on,
    /// each call records the call probe `kosmo-scratchpad::undo` of
    /// `kosmo-testkit`; without it no probe code is compiled.
    pub fn undo(&mut self) -> Result<UndoOutcome, Rejected> {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-scratchpad::undo");
        let line = &mut self.line;
        let undone = self.undo.undo(|state| line.restore(state).map(|_| ()))?;
        if undone == UndoOutcome::Applied {
            return Ok(undone);
        }
        let entries = self.removed.undo();
        if entries.is_empty() {
            return Ok(UndoOutcome::Empty);
        }
        self.history.extend(entries);
        self.history.sort_by_key(Entry::id);
        Ok(UndoOutcome::Applied)
    }

    /// Redoes what was undone last, an edit of the current line or a deletion.
    /// [`next_redo`](Scratchpad::next_redo) says which it will be.
    ///
    /// Any new change leaves nothing to redo: an edit, an accepted submission,
    /// a deletion. Moving the cursor, a result that arrives and a
    /// back-computation are none.
    ///
    /// Restoring a different line content increases the source version by
    /// exactly 1 and leaves the history unchanged. Redoing a deletion does what
    /// the deletion did. When there is nothing to redo, returns
    /// `Ok(UndoOutcome::Empty)` and changes nothing.
    ///
    /// With the feature `call-probes`, which only the command line turns on,
    /// each call records the call probe `kosmo-scratchpad::redo` of
    /// `kosmo-testkit`; without it no probe code is compiled.
    pub fn redo(&mut self) -> Result<UndoOutcome, Rejected> {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-scratchpad::redo");
        // The edits were undone before the deletions, so they come after them.
        let (history, back) = (&mut self.history, &mut self.back);
        let deleted = self.removed.redo(|ids| {
            for id in ids {
                back.withdraw(*id);
            }
            let gone = |entry: &mut Entry| ids.contains(&entry.id());
            history.extract_if(.., gone).collect()
        });
        if deleted {
            return Ok(UndoOutcome::Applied);
        }
        let line = &mut self.line;
        self.undo.redo(|state| line.restore(state).map(|_| ()))
    }

    /// Applies `edit` to the line and records an undo step at `time` when it
    /// changed the content. An edit that does more than type or delete
    /// characters where the cursor stood is a step of its own, whatever its
    /// `kind`. Every editing operation of the Scratchpad goes through here but
    /// [`recall_at`](Scratchpad::recall_at), which is a step also when the content
    /// stays the same.
    ///
    /// With the feature `call-probes`, which only the command line turns on,
    /// each call records the call probe `kosmo-scratchpad::edit` of
    /// `kosmo-testkit`; without it no probe code is compiled.
    fn record_edit<E>(
        &mut self,
        kind: EditKind,
        time: MonoTime,
        edit: impl FnOnce(&mut EditBuffer) -> Result<(), E>,
    ) -> Result<(), E> {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-scratchpad::edit");
        let before = self.line.state();
        let before_version = self.line.version();
        edit(&mut self.line)?;
        let after = self.line.state();
        if self.line.version() != before_version {
            let effective = if before.only_types_to(&after) {
                kind
            } else {
                EditKind::Atomic
            };
            self.undo.record(before, after, effective, time);
            self.removed.drop_redo();
        } else if after != before {
            // Backspace behind a template and Delete before one only move the
            // cursor into it, and a `)` or a `,` in a function out of its slot.
            self.undo.close_group();
        }
        Ok(())
    }

    /// The region's current versions: the source version of the current
    /// line, and the context and settings versions.
    pub fn versions(&self) -> Versions {
        Versions {
            source: self.line.version(),
            context: self.context,
            settings: self.settings,
        }
    }

    /// The group of the latest accepted submission, if any. A refused
    /// submission does not become the latest, and a cancelled or failed one
    /// stays the latest until another is accepted.
    pub fn latest(&self) -> Option<GroupId> {
        self.latest.map(|members| members.id)
    }

    /// The entries of the history, oldest first, at most
    /// [`MAX_HISTORY_ENTRIES`].
    pub fn history(&self) -> &[Entry] {
        &self.history
    }

    /// The entry of the group `id`, unless it was evicted, deleted or never
    /// accepted.
    pub fn entry(&self, id: GroupId) -> Option<&Entry> {
        find(&self.history, id)
    }

    /// The entry of the group `id` in the history or among the deleted ones
    /// that can still come back.
    ///
    /// Terminal states reach both. So whoever keeps a result slot the same as
    /// its entry reads the entry here, also when the user has deleted it.
    pub fn kept_entry(&self, id: GroupId) -> Option<&Entry> {
        self.entry(id).or_else(|| find(self.removed.entries(), id))
    }

    /// The group of the newest entry of the history that is older than `id`,
    /// which need not have an entry itself.
    pub fn entry_before(&self, id: GroupId) -> Option<GroupId> {
        let mut ids = self.history.iter().map(Entry::id);
        ids.rfind(|entry| *entry < id)
    }

    /// The group of the oldest entry of the history that is newer than `id`,
    /// which need not have an entry itself.
    pub fn entry_after(&self, id: GroupId) -> Option<GroupId> {
        let mut ids = self.history.iter().map(Entry::id);
        ids.find(|entry| *entry > id)
    }

    /// Deletes the entry of the group `id` from the history and tells whether
    /// there was one. [`undo`](Scratchpad::undo) brings it back.
    ///
    /// Its jobs run on, and their results still go into it. Its
    /// back-computation is cancelled, which
    /// [`take_cancels`](Scratchpad::take_cancels) then has, and those of it
    /// that wait leave the queue. The queue goes on without them, so ask for
    /// the [next one](Scratchpad::next_back_computation) again. The current
    /// line, the versions and the latest submission stay as they are, and so
    /// does a result slot that shows the entry.
    ///
    /// With the feature `call-probes`, which only the command line turns on,
    /// each call records the call probe `kosmo-scratchpad::delete_entry` of
    /// `kosmo-testkit`; without it no probe code is compiled.
    pub fn delete_entry(&mut self, id: GroupId) -> bool {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-scratchpad::delete_entry");
        let entries = self.history.extract_if(.., |entry| entry.id() == id);
        let entries = entries.collect();
        self.remove(entries, false) > 0
    }

    /// Deletes every entry of the history, as
    /// [`delete_entry`](Scratchpad::delete_entry) deletes one, and gives their
    /// number. [`undo`](Scratchpad::undo) brings all of them back at once.
    ///
    /// With the feature `call-probes`, which only the command line turns on,
    /// each call records the call probe `kosmo-scratchpad::clear_history` of
    /// `kosmo-testkit`; without it no probe code is compiled.
    pub fn clear_history(&mut self) -> usize {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-scratchpad::clear_history");
        let entries = core::mem::take(&mut self.history);
        self.remove(entries, true)
    }

    /// Keeps `entries`, which left the history, for one step of undo.
    fn remove(&mut self, entries: Vec<Entry>, clearing: bool) -> usize {
        for entry in &entries {
            self.back.withdraw(entry.id());
        }
        let removed = entries.len();
        if removed > 0 {
            self.undo.drop_redo();
        }
        self.removed.remove(entries, clearing);
        removed
    }

    /// Evicts the oldest entries, in the history or deleted, until the rest is
    /// within the bounds of the history. The newest entry always stays. An
    /// entry that is evicted takes its back-computations along.
    fn evict(&mut self) {
        loop {
            let entries = || self.history.iter().chain(self.removed.entries());
            let count = entries().count();
            let bytes: usize = entries().map(Entry::bytes).sum();
            let beyond = count > self.capacity || (bytes > self.most_bytes && count > 1);
            let Some(oldest) = entries().map(Entry::id).min().filter(|_| beyond) else {
                return;
            };
            self.history.retain(|entry| entry.id() != oldest);
            self.removed.evict(oldest);
            self.back.withdraw(oldest);
            self.evicted = Some(oldest);
        }
    }

    /// Why the group `id` has no entry in the history.
    fn missing(&self, id: GroupId) -> NotReused {
        if self.kept_entry(id).is_some() {
            NotReused::Deleted(id)
        } else if self.evicted.is_some_and(|evicted| id <= evicted) {
            NotReused::Evicted(id)
        } else {
            NotReused::NotFound(Some(id))
        }
    }

    /// The number of delivered terminal states whose entry was neither in the
    /// history nor among the deleted ones that can come back.
    pub const fn discarded(&self) -> u64 {
        self.discarded
    }

    /// Inserts a character at the cursor, as
    /// [`EditBuffer::insert_char`] does, recording undo at [`MonoTime::ZERO`].
    pub fn insert_char(&mut self, c: char) -> Result<(), Rejected> {
        self.insert_char_at(c, MonoTime::ZERO)
    }

    /// Inserts a character at the cursor and records local undo at `time`.
    pub fn insert_char_at(&mut self, c: char, time: MonoTime) -> Result<(), Rejected> {
        self.record_edit(EditKind::InsertChar, time, |line| line.insert_char(c))
    }

    /// Types a character at the cursor as a formula is edited in two
    /// dimensions, as [`EditBuffer::type_char`] does, and records local undo at
    /// `time`. A character that adds a template or goes behind the one that the
    /// cursor was in is a step of its own; one that only moves the cursor out of
    /// a slot ends the step before it.
    ///
    /// A `(` after the name of a function that has a template is typed and then
    /// becomes that template with the name, as
    /// [`EditBuffer::complete_function`] does. These are two steps, so undoing
    /// one gives the characters back, and they stay characters then.
    pub fn type_char_at(&mut self, c: char, time: MonoTime) -> Result<(), Rejected> {
        self.record_edit(EditKind::InsertChar, time, |line| line.type_char(c))?;
        if c == '(' && self.line.typed_function().is_some() {
            self.record_edit(EditKind::Atomic, time, EditBuffer::complete_function)?;
        }
        Ok(())
    }

    /// Inserts text at the cursor, as [`EditBuffer::insert_text`] does,
    /// recording an atomic undo step at [`MonoTime::ZERO`].
    pub fn insert_text(&mut self, text: &str) -> Result<(), Rejected> {
        self.insert_text_at(text, MonoTime::ZERO)
    }

    /// Inserts text at the cursor and records an atomic local undo step at
    /// `time`.
    pub fn insert_text_at(&mut self, text: &str, time: MonoTime) -> Result<(), Rejected> {
        self.record_edit(EditKind::Atomic, time, |line| line.insert_text(text))
    }

    /// Puts a template, a call of a function or a name in at the cursor, as
    /// [`EditBuffer::insert`] does, and records an atomic local undo step at
    /// `time`.
    pub fn insert_at(&mut self, insertion: Insertion, time: MonoTime) -> Result<(), Rejected> {
        self.record_edit(EditKind::Atomic, time, |line| line.insert(insertion))
    }

    /// Inserts a copy of `fragment` from `snapshot` at the cursor, adding
    /// grouping brackets where needed, and records an atomic local undo step
    /// at `time`.
    pub fn insert_fragment_at(
        &mut self,
        snapshot: &kosmo_math_model::Snapshot,
        fragment: Fragment,
        time: MonoTime,
    ) -> Result<(), Rejected> {
        self.record_edit(EditKind::Atomic, time, |line| {
            line.insert_fragment(snapshot, fragment)
        })
    }

    /// Deletes the selection or the item before the cursor, as
    /// [`EditBuffer::delete_backward`] does, recording undo at
    /// [`MonoTime::ZERO`].
    pub fn delete_backward(&mut self) -> Result<(), Rejected> {
        self.delete_backward_at(MonoTime::ZERO)
    }

    /// Deletes the selection or the item before the cursor and records local
    /// undo at `time`.
    pub fn delete_backward_at(&mut self, time: MonoTime) -> Result<(), Rejected> {
        self.record_edit(EditKind::DeleteBackward, time, EditBuffer::delete_backward)
    }

    /// Deletes the selection or the item after the cursor, as
    /// [`EditBuffer::delete_forward`] does, recording undo at
    /// [`MonoTime::ZERO`].
    pub fn delete_forward(&mut self) -> Result<(), Rejected> {
        self.delete_forward_at(MonoTime::ZERO)
    }

    /// Deletes the selection or the item after the cursor and records local
    /// undo at `time`.
    pub fn delete_forward_at(&mut self, time: MonoTime) -> Result<(), Rejected> {
        self.record_edit(EditKind::DeleteForward, time, EditBuffer::delete_forward)
    }

    /// Moves the cursor one item to the left, as
    /// [`EditBuffer::move_left`] does, and closes the active undo group.
    pub fn move_left(&mut self) {
        self.line.move_left();
        self.undo.close_group();
    }

    /// Moves the cursor one item to the right, as
    /// [`EditBuffer::move_right`] does, and closes the active undo group.
    pub fn move_right(&mut self) {
        self.line.move_right();
        self.undo.close_group();
    }

    /// Moves the cursor to the start of the line, as
    /// [`EditBuffer::move_to_start`] does, and closes the active undo group.
    pub fn move_to_start(&mut self) {
        self.line.move_to_start();
        self.undo.close_group();
    }

    /// Moves the cursor to the end of the line, as
    /// [`EditBuffer::move_to_end`] does, and closes the active undo group.
    pub fn move_to_end(&mut self) {
        self.line.move_to_end();
        self.undo.close_group();
    }

    /// Moves the cursor to `place`, as [`EditBuffer::move_to`] does. That
    /// closes the active undo group, unless the cursor is there already and
    /// nothing is selected. The answer is `false` when the line has no such
    /// position.
    pub fn move_to(&mut self, place: Position) -> bool {
        self.go(|line| line.move_to(place))
    }

    /// Moves the cursor to the first hole that the line has when it is read
    /// from `start`, as [`EditBuffer::move_to_first_hole`] does. That closes the
    /// active undo group, unless the cursor is there already and nothing is
    /// selected. The answer is `false` when the line has none.
    pub fn move_to_first_hole(&mut self, start: Start) -> bool {
        self.go(|line| line.move_to_first_hole(start))
    }

    /// Moves the cursor to the nearest hole after it that the line has when it
    /// is read from `start`, as [`EditBuffer::move_to_next_hole`] does. That
    /// closes the active undo group. The answer is `false`, and the group stays
    /// open, when there is none.
    pub fn move_to_next_hole(&mut self, start: Start) -> bool {
        self.go(|line| line.move_to_next_hole(start))
    }

    /// Moves the cursor to the nearest hole before it, as
    /// [`move_to_next_hole`](Scratchpad::move_to_next_hole) does to the one
    /// after it.
    pub fn move_to_previous_hole(&mut self, start: Start) -> bool {
        self.go(|line| line.move_to_previous_hole(start))
    }

    /// Moves the cursor by `step` and closes the active undo group when that
    /// changed the cursor or the selection.
    fn go(&mut self, step: impl FnOnce(&mut EditBuffer) -> bool) -> bool {
        let before = (self.line.cursor(), self.line.selection());
        let found = step(&mut self.line);
        if (self.line.cursor(), self.line.selection()) != before {
            self.undo.close_group();
        }
        found
    }

    /// Moves the active end of the selection one item to the left, as
    /// [`EditBuffer::extend_left`] does, and closes the active undo group.
    pub fn extend_left(&mut self) {
        self.line.extend_left();
        self.undo.close_group();
    }

    /// Moves the active end of the selection one item to the right, as
    /// [`EditBuffer::extend_right`] does, and closes the active undo group.
    pub fn extend_right(&mut self) {
        self.line.extend_right();
        self.undo.close_group();
    }

    /// Selects the whole line, as [`EditBuffer::select_all`] does, and
    /// closes the active undo group.
    pub fn select_all(&mut self) {
        self.line.select_all();
        self.undo.close_group();
    }

    /// Empties the line, as [`EditBuffer::clear`] does, recording an atomic
    /// undo step at [`MonoTime::ZERO`]. Clearing a line that is not empty is
    /// an edit, which increases the source version.
    pub fn clear(&mut self) -> Result<(), Rejected> {
        self.clear_at(MonoTime::ZERO)
    }

    /// Empties the line and records an atomic local undo step at `time`.
    pub fn clear_at(&mut self, time: MonoTime) -> Result<(), Rejected> {
        self.record_edit(EditKind::Atomic, time, EditBuffer::clear)
    }

    /// Inserts a copy of the items `items` of a line of the entry of the
    /// group `id` at the cursor of the current line, replacing the selection if
    /// there is one, with brackets where fragment insertion adds them.
    ///
    /// The range is a half-open range of items of the entry's input, for
    /// [`Part::Input`], or of its value read back into a line of its own,
    /// for [`Part::Result`]; any range of either line can be reused, not
    /// only one that forms an operand. Only a value of a kind that an input
    /// line holds can be reused as a result, without its condition: its
    /// display text is read back when it is reused. A copy that
    /// changes the line increases its source version by exactly 1, and the
    /// entry stays as it was. An empty range changes nothing when nothing
    /// is selected; with a selection it deletes the selection, as any
    /// insertion replaces it.
    ///
    /// When nothing can be reused, the reason says why and nothing changes:
    /// not the line, its cursor, its selection or its source version.
    pub fn reuse(&mut self, id: GroupId, part: Part, items: Range<usize>) -> Result<(), NotReused> {
        self.reuse_at(id, part, items, MonoTime::ZERO)
    }

    /// Inserts a copy of the whole result of the newest entry of the history,
    /// as [`reuse_whole_at`](Scratchpad::reuse_whole_at) does with
    /// [`Part::Result`].
    pub fn reuse_last_result_at(&mut self, time: MonoTime) -> Result<(), NotReused> {
        let newest = self.history.last().ok_or(NotReused::NotFound(None))?;
        self.reuse_whole_at(newest.id(), Part::Result, time)
    }

    /// Inserts a copy of the whole input or of the whole result of the entry
    /// of the group `id`, as [`reuse_at`](Scratchpad::reuse_at) does with a
    /// range of it: at the cursor or in place of the selection, templates
    /// included, in brackets where the line needs them, and as one step for
    /// undo. What the line held beside the selection stays.
    pub fn reuse_whole_at(
        &mut self,
        id: GroupId,
        part: Part,
        time: MonoTime,
    ) -> Result<(), NotReused> {
        self.copy(id, part, None, time)
    }

    /// Replaces the whole line by a copy of the input of the entry of the group
    /// `id`, templates included, and puts the cursor behind it.
    ///
    /// It is always one step for undo, also when the line has the same formula
    /// already, so that a caller can change something of its own with it. It
    /// returns the number of the step, which
    /// [`next_undo_step`](Scratchpad::next_undo_step) and
    /// [`next_redo_step`](Scratchpad::next_redo_step) give when it is next. Undo
    /// brings back the line with its cursor and its selection. When the entry is
    /// not there, the reason says why and nothing changes.
    ///
    /// With the feature `call-probes`, which only the command line turns on,
    /// each call records the call probe `kosmo-scratchpad::recall` of
    /// `kosmo-testkit`; without it no probe code is compiled.
    pub fn recall_at(&mut self, id: GroupId, time: MonoTime) -> Result<u64, NotReused> {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-scratchpad::recall");
        let input = self.source(id, Part::Input)?;
        let mut whole = self.line.clone();
        whole.select_all();
        insert(&mut whole, &input, None)?;
        let before = self.line.state();
        self.line = whole;
        self.removed.drop_redo();
        let after = self.line.state();
        Ok(self.undo.record(before, after, EditKind::Atomic, time))
    }

    /// Whether the whole input or the whole result of the entry of the group `id`
    /// can be reused now, and the reason why not, which is that of
    /// [`reuse_whole_at`](Scratchpad::reuse_whole_at). It changes nothing.
    ///
    /// With the feature `call-probes`, which only the command line turns on,
    /// each call records the call probe `kosmo-scratchpad::can_reuse` of
    /// `kosmo-testkit`; without it no probe code is compiled.
    pub fn can_reuse(&self, id: GroupId, part: Part) -> Result<(), NotReused> {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-scratchpad::can_reuse");
        let snapshot = self.source(id, part)?;
        insert(&mut self.line.clone(), &snapshot, None)
    }

    /// The line that `part` of the entry of the group `id` is reused from.
    fn source(&self, id: GroupId, part: Part) -> Result<Snapshot, NotReused> {
        let entry = self.entry(id).ok_or_else(|| self.missing(id))?;
        match part {
            Part::Input => Ok(entry.input().clone()),
            Part::Result => read_result(entry),
        }
    }

    /// Inserts a copy of a history entry's input or result fragment and
    /// records an atomic local undo step at `time`.
    ///
    /// With the feature `call-probes`, which only the command line turns on,
    /// each call records the call probe `kosmo-scratchpad::reuse` of
    /// `kosmo-testkit`; without it no probe code is compiled.
    pub fn reuse_at(
        &mut self,
        id: GroupId,
        part: Part,
        items: Range<usize>,
        time: MonoTime,
    ) -> Result<(), NotReused> {
        self.copy(id, part, Some(items), time)
    }

    /// Copies the items `items` of `part` into the line, or all of them.
    fn copy(
        &mut self,
        id: GroupId,
        part: Part,
        items: Option<Range<usize>>,
        time: MonoTime,
    ) -> Result<(), NotReused> {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-scratchpad::reuse");
        let snapshot = self.source(id, part)?;
        self.record_edit(EditKind::Atomic, time, |line| {
            insert(line, &snapshot, items)
        })
    }

    /// The first step of a submission: converts the current line into a
    /// group of one exact job of one request and gives it with the pending
    /// value that [`accept`](Scratchpad::accept) takes once the job layer has
    /// answered. [`Prepared::with_approximate`] adds an approximate job.
    ///
    /// The request has `operation`, `variable` and the linear text of the
    /// line, and the job has the session `session`, which the caller opened
    /// on its job layer, the limits `limits` and, when `time_limit` is
    /// given, that time limit in nanoseconds. Its versions are the source
    /// version of the line's snapshot and the Scratchpad's context and
    /// settings versions. The pending value keeps the snapshot and the
    /// versions, so later edits of the line do not change the entry that
    /// the submission will get.
    ///
    /// Preparing changes nothing: neither the line nor its source version.
    /// The line is checked first, read from the start symbol that
    /// [`input_start`](kosmo_math_kalyx::input_start) gives for the
    /// operation: an empty, incomplete or invalid line is not converted,
    /// whatever the variable, and gives its holes or its first invalid part
    /// instead, as [`NotPrepared::NotConverted`]. Then a
    /// variable longer than [`MAX_VARIABLE_BYTES`] gives
    /// [`NotPrepared::VariableTooLong`], so that the variable of every entry
    /// of the history stays bounded.
    pub fn prepare(
        &self,
        session: SessionId,
        operation: Operation,
        variable: &str,
        limits: Limits,
        time_limit: Option<u64>,
    ) -> Result<Prepared, NotPrepared> {
        let operands = Vec::new();
        self.prepare_with_operands(session, operation, variable, operands, limits, time_limit)
    }

    /// The first step of a submission whose request has the operands
    /// `operands` beside the current line, such as the bindings of a
    /// substitution, each as its role and the snapshot of its line.
    ///
    /// It is [`prepare`](Scratchpad::prepare) in everything else. After the
    /// current line the lines of the operands are checked in their order,
    /// each from the start symbol of its role, and the first that is not
    /// complete gives [`NotPrepared::Operand`]. The versions are those of
    /// the current line: the operands belong to this submission alone, and
    /// the entry that it will get keeps their snapshots.
    ///
    /// With the feature `call-probes`, which only the command line turns on,
    /// each call records the call probe `kosmo-scratchpad::prepare` of
    /// `kosmo-testkit`; without it no probe code is compiled.
    pub fn prepare_with_operands(
        &self,
        session: SessionId,
        operation: Operation,
        variable: &str,
        operands: Vec<(OperandRole, Snapshot)>,
        limits: Limits,
        time_limit: Option<u64>,
    ) -> Result<Prepared, NotPrepared> {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-scratchpad::prepare");
        let lines = operands.into_iter().fold(
            RequestLines::new(self.line.snapshot()),
            |lines, (role, line)| lines.with_operand(role, line),
        );
        let request = lines
            .request(operation, variable)
            .map_err(|line| match line {
                LineNotConverted { operand: 0, reason } => NotPrepared::NotConverted(reason),
                line => NotPrepared::Operand(line),
            })?;
        if variable.len() > MAX_VARIABLE_BYTES {
            return Err(NotPrepared::VariableTooLong {
                bytes: variable.len(),
            });
        }
        let versions = Versions {
            source: lines.input().version(),
            context: self.context,
            settings: self.settings,
        };
        let mut submission = Submission::new(session, versions, request).with_limits(limits);
        if let Some(nanos) = time_limit {
            submission = submission.with_time_limit(nanos);
        }
        Ok(Prepared {
            group: GroupRequest::from(submission),
            pending: Pending::new(lines, versions, operation, variable),
        })
    }

    /// The second step of a submission: takes the job layer's answer to a
    /// prepared submission with its pending value.
    ///
    /// When the job layer accepted the submission as the group `id`, the
    /// group becomes the latest submission and its entry, with the snapshots
    /// and the versions of `pending`, is appended to the history. The oldest
    /// entries are evicted as long as there are more than
    /// [`MAX_HISTORY_ENTRIES`] or they count more than [`MAX_HISTORY_BYTES`],
    /// those that were deleted and can come back included. The jobs of an
    /// evicted entry are not cancelled: their terminal states, when they are
    /// delivered, count toward the discard count. Accepting also clears the
    /// edits of the current line that could be undone and leaves nothing to
    /// redo, while the deletions can still be undone, and it drops the
    /// back-computations, as
    /// [`drop_back_computations`](Scratchpad::drop_back_computations) does, so
    /// [`take_cancels`](Scratchpad::take_cancels) can have one to cancel. It
    /// returns `id`.
    ///
    /// When the job layer refused the submission, nothing changes, neither what
    /// can be undone nor what can be redone, and the refusal comes back as
    /// [`NotAccepted::Refused`]. Nothing changes either for an identity that
    /// does not come after the last accepted job, which another job layer or
    /// a second answer would give, as [`NotAccepted::NotAfterLatest`]: the job
    /// layer did accept those jobs, and unless they are the jobs of an entry
    /// already, the caller cancels them or takes their terminal states without
    /// delivering them here.
    ///
    /// With the feature `call-probes`, which only the command line turns on,
    /// each call records the call probe `kosmo-scratchpad::accept` of
    /// `kosmo-testkit`; without it no probe code is compiled.
    pub fn accept(
        &mut self,
        pending: Pending,
        answer: Result<GroupId, kosmo_jobs::Rejected>,
    ) -> Result<GroupId, NotAccepted> {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-scratchpad::accept");
        let id = answer.map_err(NotAccepted::Refused)?;
        self.is_new(id)?;
        let members = Members {
            id,
            pair: pending.pair,
        };
        self.latest = Some(members);
        self.last = members.last();
        self.open.accept(members);
        self.drop_back_computations();
        self.history.push(Entry::new(members, pending));
        self.evict();
        self.undo.commit();
        self.removed.drop_redo();
        Ok(id)
    }

    /// Refuses an identity that does not come after the last accepted job.
    fn is_new(&self, id: GroupId) -> Result<(), NotAccepted> {
        match self.latest() {
            Some(latest) if id.first().get() <= self.last => {
                Err(NotAccepted::NotAfterLatest { id, latest })
            }
            _ => Ok(()),
        }
    }

    /// Delivers the terminal state of a job, which the caller took from its
    /// job layer.
    ///
    /// Only terminal states of this Scratchpad's job layer, the one that
    /// accepted its submissions, may be delivered: job identities count up
    /// within one job layer, so a terminal state of another job layer can
    /// carry the identity of a different job that has an entry here.
    ///
    /// The result is judged against the Scratchpad's current versions and
    /// latest submission, from the group and the versions of the job, so
    /// both results of a pair are judged alike. The terminal state goes into
    /// the column of its job in the entry of the group, read against the
    /// lines of the entry, whatever the judgement: the entry keeps the
    /// results of its own submission. Without an entry, because it was
    /// evicted or the job was never accepted here, the terminal state counts
    /// toward the discard count. A column that has an outcome already keeps
    /// it.
    ///
    /// The result of a back-computation goes into the entry that it was for.
    /// A value takes the place of the whole column, also after a request to
    /// cancel it, when the job ended first. Anything else leaves the column as
    /// it is, and [`back_state`](Scratchpad::back_state) says why there was no
    /// value, unless another was queued for the column since. When it ends
    /// cancelled without a request of this Scratchpad, somebody cancelled the
    /// whole session, and the queue is emptied too.
    ///
    /// A result makes its entry count more bytes. When the entries count more
    /// than [`MAX_HISTORY_BYTES`] then, the oldest are evicted, which can be the
    /// one that just took the result.
    ///
    /// The Scratchpad keeps no current result: whoever shows one writes what
    /// the entry then shows into its result slot, once the entry has something
    /// to show, by a delivery of the slot when the judgement is current and by
    /// a replacement otherwise, so that a slot that holds the entry follows it.
    ///
    /// With the feature `call-probes`, which only the command line turns on,
    /// each call records the call probe `kosmo-scratchpad::deliver` of
    /// `kosmo-testkit`; without it no probe code is compiled.
    pub fn deliver(&mut self, terminal: &Terminal) -> Delivery {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-scratchpad::deliver");
        let delivery = self.take_in(terminal);
        self.evict();
        delivery
    }

    /// Delivers a terminal state and lets the entries count what they then do.
    fn take_in(&mut self, terminal: &Terminal) -> Delivery {
        let job = terminal.id();
        self.back.release();
        if self.back.is_running(job)
            && let Some(running) = self.back.finish()
        {
            return self.deliver_back(terminal, &running);
        }
        self.open.end(job);
        let found = kept_mut(&mut self.history, &mut self.removed)
            .find_map(|entry| entry.members().role(job).map(|role| (entry, role)));
        // The group of a job without an entry is not the latest, whose entry
        // is the newest, so the job can stand for it in the judgement.
        let group = found
            .as_ref()
            .map_or(GroupId::new(job), |(entry, _)| entry.id());
        let (destination, entry) = match found {
            Some((entry, role)) => {
                if entry.finish(role, terminal) {
                    (Destination::Entry, Some(group))
                } else {
                    (Destination::AlreadyFinished, Some(group))
                }
            }
            None => {
                self.discarded = self.discarded.saturating_add(1);
                (Destination::Discarded, None)
            }
        };
        Delivery {
            judgement: judge(
                terminal.versions(),
                &group,
                self.versions(),
                self.latest().as_ref(),
            ),
            destination,
            entry,
            back: None,
        }
    }

    /// Delivers the terminal state of the back-computation `running`.
    fn deliver_back(&mut self, terminal: &Terminal, running: &Running) -> Delivery {
        let versions = terminal.versions();
        let outcome = Outcome::read(terminal, running.operation, &running.lines, versions);
        let Wanted { group, column, .. } = running.wanted;
        let cancelled = outcome.state() == TerminalState::Cancelled;
        // A cancellation that came after the end changed nothing.
        let asked = running.cancel.filter(|_| cancelled);
        if asked.is_none() && cancelled {
            self.back.empty();
        }
        let entry =
            kept_mut(&mut self.history, &mut self.removed).find(|entry| entry.id() == group);
        let found = entry.is_some();
        match entry {
            None => self.discarded = self.discarded.saturating_add(1),
            Some(entry) if outcome.is_value() => {
                entry.replace(column, outcome);
                self.back.satisfy(&running.wanted);
            }
            Some(entry) => {
                let replaced = running.cancel == Some(Cause::Replaced);
                if asked != Some(Cause::Gone) && !replaced {
                    entry.note_no_value(column, NoValue::of(&outcome));
                }
                // One that ended by itself was tried, also when it was replaced.
                if asked.is_none() {
                    entry.note_in_vain(column);
                }
            }
        }
        let id = GroupId::new(terminal.id());
        Delivery {
            judgement: judge(versions, &id, self.versions(), self.latest().as_ref()),
            destination: if found {
                Destination::Entry
            } else {
                Destination::Discarded
            },
            entry: found.then_some(group),
            back: Some(column),
        }
    }

    /// Asks for `digits` digits of the column `column` of the entry of the
    /// group `id`, as the user does.
    ///
    /// The request goes to the front of the queue, in place of one that
    /// waits there for the same column. A back-computation that runs for the
    /// same column is cancelled, which
    /// [`take_cancels`](Scratchpad::take_cancels) then has, and the column
    /// keeps its value until the new one has another. Nothing is queued while
    /// the approximate job of the group runs, or the exact one of a group
    /// without it, since an approximation takes the exact value where it can.
    ///
    /// # Errors
    ///
    /// Why nothing was queued.
    pub fn ask(&mut self, id: GroupId, column: BackColumn, digits: u32) -> Result<(), NotAsked> {
        let entry = self.entry(id).ok_or(NotAsked::NotInHistory(id))?;
        let first = match entry.approximate() {
            Column::Absent => entry.exact(),
            approximate => approximate,
        };
        if first.is_pending() {
            return Err(NotAsked::FirstNotEnded);
        }
        self.back.ask(id, column, digits);
        self.forget_no_value(id, column);
        Ok(())
    }

    /// Forgets why an earlier back-computation gave no value, because another
    /// is queued: should that one leave the queue, nothing is left of either.
    fn forget_no_value(&mut self, id: GroupId, column: BackColumn) {
        if let Some(entry) = find_mut(&mut self.history, id) {
            entry.forget_no_value(column);
        }
    }

    /// Queues an approximation with `digits` digits for the column `column`
    /// of the entry of the group `id`, as a display mode does that shows this
    /// column, and tells whether it did.
    ///
    /// It does so when every job of the group has ended, the column has no
    /// value, no approximation for it runs or waits, and none was tried in
    /// vain. An approximation was tried in vain when it ended without a value,
    /// and as soon as the user cancelled it; one that ended because it was
    /// cancelled for another reason was not. Those queued here go from the
    /// newest entry to the oldest, behind what the user asked for. Whether
    /// there is an expression to compute is up to the caller.
    ///
    /// Call it at two moments only: for every entry when the display mode is
    /// entered, and in that mode for an entry when the last job of its group
    /// has ended. Do not call it when a back-computation has ended, for which
    /// [`Delivery::back`](crate::Delivery::back) is set: one that an accepted
    /// submission cancelled would come back at once.
    pub fn want(&mut self, id: GroupId, column: BackColumn, digits: u32) -> bool {
        let missing = |entry: &Entry| {
            let has_value = entry.column(column).has_value();
            !entry.is_pending() && !has_value && !entry.was_in_vain(column)
        };
        let wanted = self.entry(id).is_some_and(missing) && !self.back.is_busy_with(id, column);
        if wanted {
            self.back.want(id, column, digits);
            self.forget_no_value(id, column);
        }
        wanted
    }

    /// Cancels the back-computation that runs, which
    /// [`take_cancels`](Scratchpad::take_cancels) then has, and empties the
    /// queue, as leaving a display mode does. An accepted submission does so
    /// too.
    pub fn drop_back_computations(&mut self) {
        self.back.cancel(Cause::Stopped);
        self.back.empty();
    }

    /// The back-computation to submit now, a group of one job in the session
    /// `session`, or `None` when there is none.
    ///
    /// At most one runs, from here until its terminal state is delivered. So
    /// ask again after every call that can let the next one go, which are
    /// [`ask`](Scratchpad::ask), [`want`](Scratchpad::want),
    /// [`deliver`](Scratchpad::deliver), [`accept`](Scratchpad::accept),
    /// [`delete_entry`](Scratchpad::delete_entry) and
    /// [`redo`](Scratchpad::redo), and when an `input` that said to wait would
    /// say something else.
    /// `unanswered` is the number of submissions of the caller that the job
    /// layer has not answered; while there is one, nothing is handed out,
    /// because its acceptance drops the queue. `input` says what to submit
    /// for the front of the queue, its entry, column and number of digits. It
    /// is asked only now, so what it takes is as new as the submission. The
    /// job has the versions of the entry and the limits
    /// [`Limits::APPROXIMATE`], whatever became of an earlier one.
    ///
    /// Hand the group to the job layer and its answer to
    /// [`accept_back`](Scratchpad::accept_back).
    pub fn next_back_computation(
        &mut self,
        session: SessionId,
        unanswered: usize,
        mut input: impl FnMut(&Entry, BackColumn, u32) -> BackInput,
    ) -> Option<GroupRequest> {
        while let Some(wanted) = self.back.next().filter(|_| unanswered == 0) {
            let entry = find_mut(&mut self.history, wanted.group)?;
            match input(entry, wanted.column, wanted.digits) {
                BackInput::Wait => return None,
                BackInput::Leave(reason) => {
                    self.back.leave_front();
                    if let Some(reason) = reason {
                        entry.note_no_value(wanted.column, NoValue::NoExpression(reason));
                    }
                }
                BackInput::Submit { request, lines } => {
                    self.back.hand_front(request.operation(), lines);
                    let job = Submission::new(session, entry.versions(), request);
                    return Some(GroupRequest::from(job.with_limits(Limits::APPROXIMATE)));
                }
            }
        }
        None
    }

    /// Takes the job layer's answer to the back-computation that was handed
    /// out.
    ///
    /// One that was refused because the job layer was full goes back to its
    /// place in the queue, as if it had never left it, and the queue waits for
    /// the next terminal state, unless it is emptied before that. When none is
    /// to come, because no group has a job that has not ended, the queue is
    /// emptied, and so it is when the job layer has no identities left. One
    /// whose cancellation was asked for in the meantime is not queued again. A
    /// refused one comes back as [`NotAccepted::Refused`].
    ///
    /// # Errors
    ///
    /// Why the back-computation does not run. For an identity that is not
    /// new, and when none was handed out, nothing changes.
    pub fn accept_back(
        &mut self,
        answer: Result<GroupId, kosmo_jobs::Rejected>,
    ) -> Result<GroupId, NotAccepted> {
        if !self.back.is_unanswered() {
            return Err(NotAccepted::NoneWaiting);
        }
        match answer {
            Ok(id) => {
                self.is_new(id)?;
                self.last = id.first().get();
                self.back.accept(id);
                Ok(id)
            }
            Err(rejected) => {
                if let Some(running) = self.back.finish() {
                    match running.cancel {
                        None => self.back.put_back(running.wanted),
                        Some(Cause::Gone | Cause::Replaced) => {}
                        Some(Cause::Stopped) => {
                            let Wanted { group, column, .. } = running.wanted;
                            let mut kept = kept_mut(&mut self.history, &mut self.removed);
                            if let Some(entry) = kept.find(|entry| entry.id() == group) {
                                entry.note_no_value(column, NoValue::Cancelled);
                            }
                        }
                    }
                }
                let full = matches!(rejected, kosmo_jobs::Rejected::Full { .. });
                if full && !self.open.is_empty() {
                    self.back.hold();
                } else {
                    self.back.empty();
                }
                Err(NotAccepted::Refused(rejected))
            }
        }
    }

    /// How the latest back-computation of the column `column` of the entry of
    /// the group `id` stands. `None` when there was none, when it gave a value,
    /// and when it left the queue without a reason. An earlier one has no say
    /// any more, also when it ends later.
    pub fn back_state(&self, id: GroupId, column: BackColumn) -> Option<BackState> {
        let entry = self.entry(id)?;
        let no_value = || entry.no_value(column).cloned().map(BackState::NoValue);
        self.back.state(id, column).or_else(no_value)
    }

    /// Whether a job of a submission has not ended, also one whose
    /// cancellation was asked for or whose entry has gone. A back-computation
    /// does not count.
    pub fn has_running_job(&self) -> bool {
        !self.open.is_empty()
    }

    /// What a cancellation by the user acts on now, or `None` when there is
    /// nothing to cancel. [`cancel`](Scratchpad::cancel) acts on the same, so
    /// a command that is shown as this says also runs.
    ///
    /// The latest submission comes first, then the back-computations, then
    /// the newest of the older submissions. What has a request to cancel
    /// already does not count, so a second cancellation goes one further.
    pub fn cancel_target(&self) -> Option<CancelTarget> {
        let newest = self.open.newest();
        let latest = newest.filter(|id| Some(*id) == self.latest());
        let back = self.back.can_cancel();
        latest
            .map(CancelTarget::Group)
            .or(back.then_some(CancelTarget::BackComputations))
            .or(newest.map(CancelTarget::Group))
    }

    /// Whether something runs, and all that runs has a request to cancel
    /// already.
    pub fn is_cancelling(&self) -> bool {
        let runs = self.has_running_job() || self.back.running().is_some();
        runs && self.cancel_target().is_none()
    }

    /// Cancels what [`cancel_target`](Scratchpad::cancel_target) gives, and
    /// gives it: every job of a group that has not ended, or the
    /// back-computation that runs with the whole queue.
    /// [`take_cancels`](Scratchpad::take_cancels) then has the identity to
    /// cancel in the job layer.
    pub fn cancel(&mut self) -> Option<CancelTarget> {
        let target = self.cancel_target()?;
        match target {
            CancelTarget::Group(id) => self.open.cancel(id),
            CancelTarget::BackComputations => {
                if let Some(wanted) = self.back.cancel(Cause::Stopped)
                    && let Some(entry) = find_mut(&mut self.history, wanted.group)
                {
                    entry.note_in_vain(wanted.column);
                }
                self.back.empty();
            }
        }
        Some(target)
    }

    /// The groups that the caller cancels in its job layer now, each given
    /// once: those of [`cancel`](Scratchpad::cancel), and the back-computation
    /// that something else cancelled. Take them after every call that can
    /// cancel: `cancel`, [`accept`](Scratchpad::accept),
    /// [`accept_back`](Scratchpad::accept_back), [`ask`](Scratchpad::ask),
    /// [`drop_back_computations`](Scratchpad::drop_back_computations), those
    /// that delete entries, [`redo`](Scratchpad::redo), and
    /// [`deliver`](Scratchpad::deliver), which can evict an entry.
    #[must_use = "each group is given once, and runs on when it is not cancelled"]
    pub fn take_cancels(&mut self) -> Vec<GroupId> {
        let back = self.back.take_cancel();
        self.open.take_cancels().chain(back).collect()
    }

    /// Whether the job layer has room for `jobs` more jobs, so far as the
    /// Scratchpad knows.
    ///
    /// Of the [`MAX_LIVE_JOBS`] places these are taken: one by each job of a
    /// submission and by a back-computation that has not ended, one by each
    /// of the `unanswered_jobs`, and those of
    /// [`set_unreported`](Scratchpad::set_unreported). The `unanswered_jobs`
    /// are the jobs of the submissions of the caller that have no answer yet,
    /// two for a pair. A back-computation without an answer is not among them:
    /// it has its place from when it is handed out.
    pub fn has_room(&self, jobs: usize, unanswered_jobs: usize) -> bool {
        let back = usize::from(self.back.running().is_some());
        let taken = [self.open.jobs(), back, self.unreported, unanswered_jobs];
        let taken = taken.into_iter().fold(0, usize::saturating_add);
        jobs <= MAX_LIVE_JOBS.saturating_sub(taken)
    }

    /// Sets the number of jobs that have ended here and still hold a place,
    /// because the backend has not reported them: jobs that were cancelled
    /// while they waited to start.
    pub const fn set_unreported(&mut self, jobs: usize) {
        self.unreported = jobs;
    }
}

/// Inserts the items `items` of the line of `snapshot`, or all of them, into
/// `line`.
fn insert(
    line: &mut EditBuffer,
    snapshot: &Snapshot,
    items: Option<Range<usize>>,
) -> Result<(), NotReused> {
    let fragment = items.map_or(Some(snapshot.line()), |items| {
        Fragment::new(snapshot.root(), items)
    });
    fragment
        .ok_or(Rejected::NotInSnapshot)
        .and_then(|fragment| line.insert_fragment(snapshot, fragment))
        .map_err(NotReused::Rejected)
}

/// The entry of the group `id` in `history`.
fn find(history: &[Entry], id: GroupId) -> Option<&Entry> {
    history.iter().find(|entry| entry.id() == id)
}

/// The same, to change it.
fn find_mut(history: &mut [Entry], id: GroupId) -> Option<&mut Entry> {
    history.iter_mut().find(|entry| entry.id() == id)
}

/// The entries that results still go into, to change them.
fn kept_mut<'a>(
    history: &'a mut [Entry],
    removed: &'a mut Removed,
) -> impl Iterator<Item = &'a mut Entry> {
    history.iter_mut().chain(removed.entries_mut())
}

#[cfg(test)]
mod tests;
