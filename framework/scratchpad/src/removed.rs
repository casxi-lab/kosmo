//! The entries that were deleted from the history and can come back.

use crate::group::GroupId;
use crate::history::Entry;

/// The deleted entries, with the deletions that each brings some of them
/// back.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Removed {
    /// In no particular order. Terminal states still reach them.
    entries: Vec<Entry>,
    /// The entries of each deletion, the latest last. None is empty, and
    /// each entry is in one.
    steps: Vec<Vec<GroupId>>,
}

impl Removed {
    /// Takes the entries of one deletion. Without an entry there is none.
    pub(crate) fn remove(&mut self, entries: Vec<Entry>) {
        if !entries.is_empty() {
            self.steps.push(entries.iter().map(Entry::id).collect());
            self.entries.extend(entries);
        }
    }

    /// Gives the entries of the latest deletion back, or none when there is
    /// no deletion left.
    pub(crate) fn restore(&mut self) -> Vec<Entry> {
        let step = self.steps.pop().unwrap_or_default();
        let entries = core::mem::take(&mut self.entries);
        let (back, rest) = entries
            .into_iter()
            .partition(|entry| step.contains(&entry.id()));
        self.entries = rest;
        back
    }

    /// Drops the entry of the group `id` for good, if it is here. A deletion
    /// that has no other entry goes with it.
    pub(crate) fn evict(&mut self, id: GroupId) {
        self.entries.retain(|entry| entry.id() != id);
        for step in &mut self.steps {
            step.retain(|entry| *entry != id);
        }
        self.steps.retain(|step| !step.is_empty());
    }

    pub(crate) fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub(crate) fn entries_mut(&mut self) -> &mut [Entry] {
        &mut self.entries
    }
}
