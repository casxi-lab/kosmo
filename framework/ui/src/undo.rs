//! Bounded linear local undo and redo stack for editing controls and models.
//!
//! Each editing region or control owns its own [`UndoStack`], keeping local
//! undo histories isolated across controls and lines. Consecutive single-step
//! edits of the same mergeable [`EditKind`] merge into one entry while the
//! injected clock advances by at most the stack's grouping window
//! ([`UNDO_GROUP_WINDOW_NS`] by default) and no explicit boundary intervenes.
//! Cursor and selection movements, focus loss and explicit boundaries close
//! the active group through [`UndoStack::close_group`]; committing or
//! submitting the line resets the local stack through [`UndoStack::commit`].
//! A stack holds at most a number of steps and, when it is given a way to
//! count its states, at most a number of bytes.

use std::collections::VecDeque;

use kosmo_types::MonoTime;

/// Default maximum number of local undo steps kept by an [`UndoStack`].
pub const DEFAULT_UNDO_DEPTH: usize = 100;

/// Default limit of the bytes that the states of an [`UndoStack`] count
/// together, for [`UndoStack::with_byte_limit`]: 4 MiB.
pub const DEFAULT_UNDO_BYTES: usize = 4 * 1024 * 1024;

/// Default grouping window in nanoseconds (500 ms) on the injected monotonic
/// clock.
pub const UNDO_GROUP_WINDOW_NS: u64 = 500_000_000;

/// Classification of a local content-changing edit for time-window grouping.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EditKind {
    /// Inserting a single character without replacing a selection.
    InsertChar,
    /// Deleting one item backward without a selection.
    DeleteBackward,
    /// Deleting one item forward without a selection.
    DeleteForward,
    /// An atomic edit that never merges with neighbours: bulk text
    /// insertion, fragment or reuse insertion, clearing, or replacing a
    /// non-empty selection.
    Atomic,
}

/// One reversible step recorded in an [`UndoStack`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UndoEntry<S> {
    before: S,
    after: S,
    kind: EditKind,
    time: MonoTime,
    /// What the two states count together; 0 without a byte limit.
    bytes: usize,
    number: u64,
}

impl<S> UndoEntry<S> {
    /// The state captured before the step (or before the first edit of a
    /// merged group).
    pub const fn before(&self) -> &S {
        &self.before
    }

    /// The state captured after the step (or after the last edit of a merged
    /// group).
    pub const fn after(&self) -> &S {
        &self.after
    }

    /// The edit classification of the entry.
    pub const fn kind(&self) -> EditKind {
        self.kind
    }

    /// The injected clock reading of the most recent edit in this entry.
    pub const fn time(&self) -> MonoTime {
        self.time
    }
}

/// The most bytes that the states of a stack may count together, and what one
/// of them counts.
#[derive(Clone, Debug)]
struct ByteLimit<S> {
    most: usize,
    count: fn(&S) -> usize,
}

/// Compares the limits only: the same function can have several addresses.
impl<S> PartialEq for ByteLimit<S> {
    fn eq(&self, other: &ByteLimit<S>) -> bool {
        self.most == other.most
    }
}

impl<S> Eq for ByteLimit<S> {}

/// The outcome of applying an undo or redo command to an [`UndoStack`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UndoOutcome {
    /// A recorded step was applied.
    Applied,
    /// No step was available, so nothing changed.
    Empty,
}

/// A bounded linear local undo and redo stack parameterized by its state
/// snapshot type `S`.
///
/// The stack stores at most `capacity` entries across its undo and redo
/// queues combined. Recording a new edit truncates any pending redo tail;
/// pushing a new unmerged entry when the undo queue is at capacity evicts
/// the oldest entry first. With a [byte limit](UndoStack::with_byte_limit) an
/// edit also evicts the oldest entries until the states count no more than
/// that, whichever of the two limits comes first; the newest entry always
/// stays.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UndoStack<S> {
    undo: VecDeque<UndoEntry<S>>,
    redo: Vec<UndoEntry<S>>,
    capacity: usize,
    byte_limit: Option<ByteLimit<S>>,
    group_window_ns: u64,
    group_open: bool,
    /// The number of the next step.
    next: u64,
}

impl<S> Default for UndoStack<S> {
    fn default() -> Self {
        Self::new()
    }
}

impl<S> UndoStack<S> {
    /// An empty stack with [`DEFAULT_UNDO_DEPTH`] capacity and
    /// [`UNDO_GROUP_WINDOW_NS`] grouping window.
    pub fn new() -> UndoStack<S> {
        UndoStack {
            undo: VecDeque::new(),
            redo: Vec::new(),
            capacity: DEFAULT_UNDO_DEPTH,
            byte_limit: None,
            group_window_ns: UNDO_GROUP_WINDOW_NS,
            group_open: false,
            next: 0,
        }
    }

    /// An empty stack with maximum depth `capacity`, or `None` when
    /// `capacity == 0`.
    pub fn with_capacity(capacity: usize) -> Option<UndoStack<S>> {
        if capacity == 0 {
            return None;
        }
        Some(UndoStack {
            undo: VecDeque::new(),
            redo: Vec::new(),
            capacity,
            byte_limit: None,
            group_window_ns: UNDO_GROUP_WINDOW_NS,
            group_open: false,
            next: 0,
        })
    }

    /// Sets the time-grouping window in nanoseconds on the injected clock.
    pub const fn with_group_window(mut self, window_ns: u64) -> UndoStack<S> {
        self.group_window_ns = window_ns;
        self
    }

    /// Limits the bytes that the states of all entries count together to
    /// `most`, where `count` says what one state counts. It is for a new
    /// stack: entries that are there already count nothing.
    pub fn with_byte_limit(mut self, most: usize, count: fn(&S) -> usize) -> UndoStack<S> {
        self.byte_limit = Some(ByteLimit { most, count });
        self
    }

    /// The limit of the bytes that the states count together, if there is one.
    pub fn byte_limit(&self) -> Option<usize> {
        self.byte_limit.as_ref().map(|limit| limit.most)
    }

    /// The bytes that the states of the undo and the redo queue count together;
    /// 0 without a byte limit.
    pub fn bytes(&self) -> usize {
        let entries = self.undo.iter().chain(&self.redo);
        entries.map(|entry| entry.bytes).sum()
    }

    /// The maximum number of undo steps retained.
    pub const fn capacity(&self) -> usize {
        self.capacity
    }

    /// The grouping window in nanoseconds.
    pub const fn group_window_ns(&self) -> u64 {
        self.group_window_ns
    }

    /// The number of steps currently available to undo.
    pub fn undo_len(&self) -> usize {
        self.undo.len()
    }

    /// The number of steps currently available to redo.
    pub fn redo_len(&self) -> usize {
        self.redo.len()
    }

    /// Whether at least one step can be undone.
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    /// Whether at least one step can be redone.
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// The number of the step that the next [`undo`](UndoStack::undo) takes
    /// back, if there is one.
    ///
    /// A step has its number from when it was recorded, through every undo and
    /// redo of it, and no other step of the stack ever has the same one; a later
    /// step has a higher one. So an application that changes something of its own
    /// with an edit finds out here that the edit is undone or made again.
    pub fn next_undo_step(&self) -> Option<u64> {
        self.undo.back().map(|entry| entry.number)
    }

    /// The number of the step that the next [`redo`](UndoStack::redo) makes
    /// again, if there is one.
    pub fn next_redo_step(&self) -> Option<u64> {
        self.redo.last().map(|entry| entry.number)
    }

    /// Whether the most recent undo entry may still merge with a subsequent
    /// compatible edit within the grouping window.
    pub const fn is_group_open(&self) -> bool {
        self.group_open
    }

    /// Records a content-changing edit transitioning from `before` to `after`
    /// at injected clock reading `time`.
    ///
    /// Any pending redo entries are discarded. When the active group is open,
    /// `kind` is not [`EditKind::Atomic`], the previous entry has the same
    /// `kind`, and `time` is not earlier than the previous entry and within
    /// `group_window_ns`, the edit merges into the top entry (keeping its
    /// original `before` state and updating `after` and `time`). Otherwise a
    /// new entry is pushed, evicting the oldest entry if the stack is already
    /// at capacity. Either way the oldest entries go while the states count
    /// more than the byte limit, except the newest entry.
    ///
    /// It returns the number of the step that the edit is in, as
    /// [`next_undo_step`](UndoStack::next_undo_step) gives it afterwards.
    pub fn record(&mut self, before: S, after: S, kind: EditKind, time: MonoTime) -> u64 {
        self.redo.clear();
        let count = self.byte_limit.as_ref().map(|limit| limit.count);
        let bytes = |state: &S| count.map_or(0, |count| count(state));
        if self.group_open
            && kind != EditKind::Atomic
            && let Some(last) = self.undo.back_mut()
            && last.kind == kind
            && time
                .as_nanos()
                .checked_sub(last.time.as_nanos())
                .is_some_and(|dt| dt <= self.group_window_ns)
        {
            last.bytes = bytes(&last.before) + bytes(&after);
            last.after = after;
            last.time = time;
            let number = last.number;
            self.evict_beyond_the_byte_limit();
            return number;
        }
        if self.undo.len() >= self.capacity {
            let _ = self.undo.pop_front();
        }
        let number = self.next;
        self.undo.push_back(UndoEntry {
            bytes: bytes(&before) + bytes(&after),
            before,
            after,
            kind,
            time,
            number,
        });
        self.next = self.next.saturating_add(1);
        self.group_open = kind != EditKind::Atomic;
        self.evict_beyond_the_byte_limit();
        number
    }

    fn evict_beyond_the_byte_limit(&mut self) {
        let Some(most) = self.byte_limit() else {
            return;
        };
        let mut bytes = self.bytes();
        while bytes > most
            && self.undo.len() > 1
            && let Some(oldest) = self.undo.pop_front()
        {
            bytes -= oldest.bytes;
        }
    }

    /// Closes the current grouping window so the next recorded edit starts a
    /// new undo step.
    pub fn close_group(&mut self) {
        self.group_open = false;
    }

    /// Drops the steps that could be redone and keeps those that can be
    /// undone. It is for whoever undoes other changes beside the edits of this
    /// stack: a new change of those leaves nothing to redo here either.
    pub fn drop_redo(&mut self) {
        self.redo.clear();
    }

    /// Marks a commit boundary (such as an accepted submission) and resets
    /// the local undo and redo history.
    pub fn commit(&mut self) {
        self.undo.clear();
        self.redo.clear();
        self.group_open = false;
    }

    /// Applies the top undo entry's `before` state via `apply`.
    ///
    /// If `apply` returns `Err`, the stack is left completely unchanged.
    ///
    /// With the feature `call-probes`, which only the command line turns on,
    /// each call records the call probe `kosmo-ui::undo` of `kosmo-testkit`;
    /// without it no probe code is compiled.
    pub fn undo<E>(&mut self, apply: impl FnOnce(&S) -> Result<(), E>) -> Result<UndoOutcome, E> {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-ui::undo");
        let Some(entry) = self.undo.back() else {
            self.group_open = false;
            return Ok(UndoOutcome::Empty);
        };
        apply(&entry.before)?;
        if let Some(entry) = self.undo.pop_back() {
            self.redo.push(entry);
        }
        self.group_open = false;
        Ok(UndoOutcome::Applied)
    }

    /// Applies the top redo entry's `after` state via `apply`.
    ///
    /// If `apply` returns `Err`, the stack is left completely unchanged.
    ///
    /// With the feature `call-probes`, which only the command line turns on,
    /// each call records the call probe `kosmo-ui::redo` of `kosmo-testkit`;
    /// without it no probe code is compiled.
    pub fn redo<E>(&mut self, apply: impl FnOnce(&S) -> Result<(), E>) -> Result<UndoOutcome, E> {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-ui::redo");
        let Some(entry) = self.redo.last() else {
            self.group_open = false;
            return Ok(UndoOutcome::Empty);
        };
        apply(&entry.after)?;
        if let Some(entry) = self.redo.pop() {
            if self.undo.len() >= self.capacity {
                let _ = self.undo.pop_front();
            }
            self.undo.push_back(entry);
        }
        self.group_open = false;
        Ok(UndoOutcome::Applied)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> MonoTime {
        MonoTime::from_nanos(n * 1_000_000)
    }

    #[test]
    fn defaults_and_capacity_validation() {
        let stack: UndoStack<String> = UndoStack::new();
        assert_eq!(stack.capacity(), DEFAULT_UNDO_DEPTH);
        assert_eq!(DEFAULT_UNDO_DEPTH, 100);
        assert_eq!(stack.group_window_ns(), UNDO_GROUP_WINDOW_NS);
        assert_eq!(UNDO_GROUP_WINDOW_NS, 500_000_000);
        assert!(!stack.can_undo());
        assert!(!stack.can_redo());
        assert!(UndoStack::<String>::with_capacity(0).is_none());
        assert_eq!(UndoStack::<String>::with_capacity(1).unwrap().capacity(), 1);
    }

    #[test]
    fn a_step_keeps_its_number_through_undo_and_redo_and_no_other_has_it() {
        let mut stack = UndoStack::with_capacity(2).unwrap();
        assert_eq!(
            (stack.next_undo_step(), stack.next_redo_step()),
            (None, None)
        );
        let record = |stack: &mut UndoStack<u8>, state: u8, kind| {
            let number = stack.record(state, state + 1, kind, ms(0));
            assert_eq!(stack.next_undo_step(), Some(number));
            number
        };
        let first = record(&mut stack, 0, EditKind::InsertChar);
        // An edit that merges into the step is no step of its own.
        assert_eq!(record(&mut stack, 1, EditKind::InsertChar), first);
        let second = record(&mut stack, 2, EditKind::Atomic);
        // The oldest step goes, and the numbers of the others stay.
        let third = record(&mut stack, 3, EditKind::Atomic);
        assert!(first < second && second < third);
        let apply = |_: &u8| Ok::<(), ()>(());
        for (undo, redo) in [(Some(second), Some(third)), (None, Some(second))] {
            stack.undo(apply).unwrap();
            assert_eq!(
                (stack.next_undo_step(), stack.next_redo_step()),
                (undo, redo)
            );
        }
        stack.redo(apply).unwrap();
        assert_eq!(stack.next_undo_step(), Some(second));
        // What cannot be made again any more leaves its number unused.
        let fourth = record(&mut stack, 9, EditKind::Atomic);
        assert!(fourth > third);
        assert_eq!(stack.next_redo_step(), None);
        // Nor does a submission, after which the steps count on.
        stack.commit();
        assert_eq!(stack.next_undo_step(), None);
        assert!(record(&mut stack, 0, EditKind::Atomic) > fourth);
    }

    #[test]
    fn generic_stack_works_for_plain_text_controls_and_time_groups_via_fake_clock() {
        #[derive(Clone, Debug, PartialEq, Eq)]
        struct TextState {
            text: String,
            cursor: usize,
        }
        let st = |s: &str, c: usize| TextState {
            text: s.to_string(),
            cursor: c,
        };

        let mut stack = UndoStack::new();

        // Two characters typed 500 ms apart (inclusive boundary) merge into one step.
        stack.record(st("", 0), st("a", 1), EditKind::InsertChar, ms(100));
        stack.record(st("a", 1), st("ab", 2), EditKind::InsertChar, ms(600));
        assert_eq!(stack.undo_len(), 1);

        // One nanosecond past 500 ms starts a new group.
        stack.record(
            st("ab", 2),
            st("abc", 3),
            EditKind::InsertChar,
            MonoTime::from_nanos(1_100_000_001),
        );
        let mut current = st("abc", 3);
        assert_eq!(stack.undo_len(), 2);

        // Undo peels the second group, then the merged first group.
        assert_eq!(
            stack.undo(|s| -> Result<(), ()> {
                current = s.clone();
                Ok(())
            }),
            Ok(UndoOutcome::Applied)
        );
        assert_eq!(current, st("ab", 2));
        assert_eq!(
            stack.undo(|s| -> Result<(), ()> {
                current = s.clone();
                Ok(())
            }),
            Ok(UndoOutcome::Applied)
        );
        assert_eq!(current, st("", 0));
        assert_eq!(
            stack.undo(|_| -> Result<(), ()> { Ok(()) }),
            Ok(UndoOutcome::Empty)
        );

        // Redo restores both groups in order.
        assert_eq!(
            stack.redo(|s| -> Result<(), ()> {
                current = s.clone();
                Ok(())
            }),
            Ok(UndoOutcome::Applied)
        );
        assert_eq!(current, st("ab", 2));
        assert_eq!(
            stack.redo(|s| -> Result<(), ()> {
                current = s.clone();
                Ok(())
            }),
            Ok(UndoOutcome::Applied)
        );
        assert_eq!(current, st("abc", 3));
        assert_eq!(
            stack.redo(|_| -> Result<(), ()> { Ok(()) }),
            Ok(UndoOutcome::Empty)
        );
    }

    #[test]
    fn switching_edit_kind_atomic_edits_close_group_and_backwards_clock_split_groups() {
        let mut stack = UndoStack::new();
        stack.record(0, 1, EditKind::InsertChar, ms(10));
        stack.record(1, 2, EditKind::DeleteBackward, ms(20));
        stack.record(2, 3, EditKind::DeleteForward, ms(30));
        stack.record(3, 4, EditKind::Atomic, ms(40));
        stack.record(4, 5, EditKind::Atomic, ms(50));
        stack.record(5, 6, EditKind::InsertChar, ms(60));
        stack.close_group();
        assert!(!stack.is_group_open());
        stack.record(6, 7, EditKind::InsertChar, ms(70));
        // A non-monotonic (earlier) clock reading never merges.
        stack.record(7, 8, EditKind::InsertChar, ms(69));
        assert_eq!(stack.undo_len(), 8);
    }

    #[test]
    fn recording_after_undo_truncates_redo_tail_and_commit_resets_stack() {
        let mut stack = UndoStack::new();
        stack.record(0, 1, EditKind::Atomic, ms(1));
        stack.record(1, 2, EditKind::Atomic, ms(2));
        let mut val = 2;
        stack
            .undo(|&s| -> Result<(), ()> {
                val = s;
                Ok(())
            })
            .unwrap();
        assert_eq!((val, stack.undo_len(), stack.redo_len()), (1, 1, 1));

        stack.record(1, 9, EditKind::Atomic, ms(3));
        assert_eq!((stack.undo_len(), stack.redo_len()), (2, 0));
        assert_eq!(
            stack.redo(|_| -> Result<(), ()> { Ok(()) }),
            Ok(UndoOutcome::Empty)
        );

        // Undo one step so both undo and redo queues are non-empty, then commit.
        stack
            .undo(|&s| -> Result<(), ()> {
                val = s;
                Ok(())
            })
            .unwrap();
        assert_eq!((val, stack.undo_len(), stack.redo_len()), (1, 1, 1));

        stack.commit();
        assert_eq!((stack.undo_len(), stack.redo_len()), (0, 0));
        assert!(!stack.is_group_open());
    }

    #[test]
    fn undo_and_redo_close_active_group_for_subsequent_mergeable_edits() {
        let mut stack = UndoStack::new();
        stack.record(0, 1, EditKind::InsertChar, ms(10));
        stack.record(1, 2, EditKind::InsertChar, ms(20));
        assert_eq!(stack.undo_len(), 1);
        assert!(stack.is_group_open());

        // Second group split explicitly at 30 ms so the exposed first group (at 20 ms)
        // stays within the 500 ms window after `undo()`.
        stack.close_group();
        stack.record(2, 3, EditKind::InsertChar, ms(30));
        assert_eq!(stack.undo_len(), 2);
        assert!(stack.is_group_open());

        // Undo closes the active group; a mergeable edit within 500 ms of the exposed
        // first group (40 ms - 20 ms = 20 ms <= 500 ms) still starts a new group.
        let mut val = 3;
        assert_eq!(
            stack.undo(|&s| -> Result<(), ()> {
                val = s;
                Ok(())
            }),
            Ok(UndoOutcome::Applied)
        );
        assert_eq!((val, stack.undo_len(), stack.redo_len()), (2, 1, 1));
        assert!(!stack.is_group_open());

        stack.record(2, 4, EditKind::InsertChar, ms(40));
        assert_eq!((stack.undo_len(), stack.redo_len()), (2, 0));

        // Undo and redo back; redo also closes the active group so a mergeable edit
        // within 500 ms (50 ms - 40 ms = 10 ms <= 500 ms) opens a third group.
        assert_eq!(
            stack.undo(|&s| -> Result<(), ()> {
                val = s;
                Ok(())
            }),
            Ok(UndoOutcome::Applied)
        );
        assert_eq!(
            stack.redo(|&s| -> Result<(), ()> {
                val = s;
                Ok(())
            }),
            Ok(UndoOutcome::Applied)
        );
        assert_eq!((val, stack.undo_len(), stack.redo_len()), (4, 2, 0));
        assert!(!stack.is_group_open());

        stack.record(4, 5, EditKind::InsertChar, ms(50));
        assert_eq!(stack.undo_len(), 3);
    }

    #[test]
    fn depth_limit_keeps_exact_cap_and_evicts_oldest_on_overflow() {
        // Exact at cap.
        let mut at_cap = UndoStack::with_capacity(3).unwrap();
        at_cap.record(0, 1, EditKind::Atomic, ms(1));
        at_cap.record(1, 2, EditKind::Atomic, ms(2));
        at_cap.record(2, 3, EditKind::Atomic, ms(3));
        assert_eq!(at_cap.undo_len(), 3);
        let mut val = 3;
        for expected in [2, 1, 0] {
            at_cap
                .undo(|&s| -> Result<(), ()> {
                    val = s;
                    Ok(())
                })
                .unwrap();
            assert_eq!(val, expected);
        }
        assert_eq!(
            at_cap.undo(|_| -> Result<(), ()> { Ok(()) }),
            Ok(UndoOutcome::Empty)
        );

        // One over cap evicts entry 0->1, so unwinding stops at 1.
        let mut over_cap = UndoStack::with_capacity(3).unwrap();
        for i in 0..4 {
            over_cap.record(i, i + 1, EditKind::Atomic, ms(i as u64));
        }
        assert_eq!(over_cap.undo_len(), 3);
        let mut val = 4;
        for expected in [3, 2, 1] {
            over_cap
                .undo(|&s| -> Result<(), ()> {
                    val = s;
                    Ok(())
                })
                .unwrap();
            assert_eq!(val, expected);
        }
        assert_eq!(
            over_cap.undo(|_| -> Result<(), ()> { Ok(()) }),
            Ok(UndoOutcome::Empty)
        );
    }

    #[test]
    fn dropping_the_redo_steps_keeps_the_undo_steps_and_the_open_group() {
        let mut stack = UndoStack::new().with_byte_limit(100, |_: &u8| 1);
        for step in 0..3 {
            stack.record(step, step + 1, EditKind::Atomic, ms(0));
        }
        let apply = |_: &u8| Ok::<(), ()>(());
        assert_eq!(stack.undo(apply), Ok(UndoOutcome::Applied));
        assert_eq!((stack.undo_len(), stack.redo_len()), (2, 1));
        stack.drop_redo();
        assert_eq!((stack.undo_len(), stack.redo_len()), (2, 0));
        assert_eq!(stack.bytes(), 4);
        assert_eq!(stack.redo(apply), Ok(UndoOutcome::Empty));

        // Typing goes on in the same step.
        stack.record(3, 4, EditKind::InsertChar, ms(0));
        stack.drop_redo();
        stack.record(4, 5, EditKind::InsertChar, ms(1));
        assert_eq!(stack.undo_len(), 3);
    }

    #[test]
    fn byte_limit_keeps_exactly_what_fits_and_evicts_the_oldest_on_overflow() {
        // A state counts as many bytes as its number says.
        fn stack(most: usize) -> UndoStack<usize> {
            UndoStack::new().with_byte_limit(most, |&state| state)
        }
        const HALF_MIB: usize = 512 * 1024;
        assert_eq!(DEFAULT_UNDO_BYTES, 4_194_304);

        // Four steps of 1 MiB are the whole limit.
        let mut full = stack(DEFAULT_UNDO_BYTES);
        assert_eq!(full.byte_limit(), Some(DEFAULT_UNDO_BYTES));
        for _ in 0..4 {
            full.record(HALF_MIB, HALF_MIB, EditKind::Atomic, ms(1));
        }
        assert_eq!((full.undo_len(), full.bytes()), (4, DEFAULT_UNDO_BYTES));
        // An undone step counts on, and undo and redo evict nothing.
        full.undo(|_| -> Result<(), ()> { Ok(()) }).unwrap();
        assert_eq!((full.undo_len(), full.redo_len()), (3, 1));
        assert_eq!(full.bytes(), DEFAULT_UNDO_BYTES);
        full.redo(|_| -> Result<(), ()> { Ok(()) }).unwrap();
        assert_eq!((full.undo_len(), full.bytes()), (4, DEFAULT_UNDO_BYTES));

        // One byte more evicts the oldest step and no other.
        let mut over = stack(DEFAULT_UNDO_BYTES);
        for step in 0..3 {
            over.record(HALF_MIB, HALF_MIB, EditKind::Atomic, ms(step));
        }
        over.record(HALF_MIB, HALF_MIB + 1, EditKind::Atomic, ms(3));
        assert_eq!(over.undo_len(), 3);
        assert_eq!(over.bytes(), DEFAULT_UNDO_BYTES - 2 * HALF_MIB + 1);
        assert_eq!(over.undo.front().unwrap().time(), ms(1));

        // The newest step stays, however much it counts.
        over.record(DEFAULT_UNDO_BYTES, 1, EditKind::Atomic, ms(4));
        assert_eq!((over.undo_len(), over.redo_len()), (1, 0));
        assert_eq!(over.bytes(), DEFAULT_UNDO_BYTES + 1);

        // A step that grows by merging counts its first and its last state.
        let mut merged = stack(10);
        merged.record(1, 2, EditKind::Atomic, ms(1));
        merged.record(2, 3, EditKind::InsertChar, ms(2));
        merged.record(3, 4, EditKind::InsertChar, ms(3));
        assert_eq!((merged.undo_len(), merged.bytes()), (2, 9));
        merged.record(4, 6, EditKind::InsertChar, ms(4));
        assert_eq!((merged.undo_len(), merged.bytes()), (1, 8));

        // Without a limit nothing is counted.
        let mut unlimited = UndoStack::new();
        unlimited.record(HALF_MIB, HALF_MIB, EditKind::Atomic, ms(1));
        assert_eq!((unlimited.byte_limit(), unlimited.bytes()), (None, 0));
    }

    #[test]
    fn failed_apply_leaves_undo_and_redo_stacks_unchanged() {
        let mut stack = UndoStack::new();
        stack.record(0, 1, EditKind::InsertChar, ms(10));
        let before_undo = stack.clone();
        assert_eq!(stack.undo(|_| Err("exhausted")), Err("exhausted"));
        assert_eq!(stack, before_undo);

        stack.undo(|_| -> Result<(), ()> { Ok(()) }).unwrap();
        let before_redo = stack.clone();
        assert_eq!(stack.redo(|_| Err("exhausted")), Err("exhausted"));
        assert_eq!(stack, before_redo);
    }
}
