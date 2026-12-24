//! The entries that were deleted from the history and can come back, with the
//! deletions that an undo takes back and a redo makes again.

use crate::group::GroupId;
use crate::history::Entry;

/// What an undo or a redo of the Scratchpad changes.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Change {
    /// An edit of the current line.
    Edit,
    /// The deletion of the entry of this group.
    Deletion(GroupId),
    /// The clearing of the history, with the number of its entries that were
    /// not evicted since.
    Clearing(usize),
}

/// The deletion of one entry, or of all of them.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Step {
    /// Whether the history was cleared, also when it had one entry only.
    clearing: bool,
    /// The groups of its entries that were not evicted since, never none.
    entries: Vec<GroupId>,
}

impl Step {
    fn change(&self) -> Option<Change> {
        let first = self.entries.first().copied();
        if self.clearing {
            Some(Change::Clearing(self.entries.len()))
        } else {
            first.map(Change::Deletion)
        }
    }
}

/// The deleted entries and the deletions.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Removed {
    /// In no particular order. Terminal states still reach them.
    entries: Vec<Entry>,
    /// The deletions that an undo takes back, the latest last. Each deleted
    /// entry is in one of them.
    undo: Vec<Step>,
    /// The deletions that were taken back, the latest last. Their entries are
    /// in the history.
    redo: Vec<Step>,
}

impl Removed {
    /// Takes the entries of a deletion, or of a clearing of the history, unless
    /// there are none. It is a new change, so nothing is left to make again.
    pub(crate) fn remove(&mut self, entries: Vec<Entry>, clearing: bool) {
        if entries.is_empty() {
            return;
        }
        self.redo.clear();
        self.undo.push(Step {
            clearing,
            entries: entries.iter().map(Entry::id).collect(),
        });
        self.entries.extend(entries);
    }

    /// Takes the latest deletion back and gives its entries, or none when there
    /// is no deletion.
    pub(crate) fn undo(&mut self) -> Vec<Entry> {
        let Some(step) = self.undo.pop() else {
            return Vec::new();
        };
        let gone = |entry: &mut Entry| step.entries.contains(&entry.id());
        let entries = self.entries.extract_if(.., gone).collect();
        self.redo.push(step);
        entries
    }

    /// Makes the deletion again that was taken back last, whose entries `take`
    /// takes out of the history, and tells whether there was one.
    pub(crate) fn redo(&mut self, take: impl FnOnce(&[GroupId]) -> Vec<Entry>) -> bool {
        let Some(step) = self.redo.pop() else {
            return false;
        };
        self.entries.extend(take(&step.entries));
        self.undo.push(step);
        true
    }

    /// Forgets the deletions that could be made again, since something else
    /// changed.
    pub(crate) fn drop_redo(&mut self) {
        self.redo.clear();
    }

    /// What [`undo`](Removed::undo) takes back.
    pub(crate) fn next_undo(&self) -> Option<Change> {
        self.undo.last().and_then(Step::change)
    }

    /// What [`redo`](Removed::redo) makes again.
    pub(crate) fn next_redo(&self) -> Option<Change> {
        self.redo.last().and_then(Step::change)
    }

    /// Drops the entry of the group `id` for good, here and from the
    /// deletions. A deletion that has no other entry goes with it.
    pub(crate) fn evict(&mut self, id: GroupId) {
        self.entries.retain(|entry| entry.id() != id);
        for steps in [&mut self.undo, &mut self.redo] {
            for step in steps.iter_mut() {
                step.entries.retain(|entry| *entry != id);
            }
            steps.retain(|step| !step.entries.is_empty());
        }
    }

    pub(crate) fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub(crate) fn entries_mut(&mut self) -> &mut [Entry] {
        &mut self.entries
    }
}
