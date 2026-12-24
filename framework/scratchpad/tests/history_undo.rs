//! Every sequence of [`LENGTH`] operations out of an edit, a submission, a
//! deletion, a clearing, an undo and a redo. After each operation the entries
//! of the history, the line, its version and what the next undo and redo change
//! are those of a reference model.
//!
//! Every sequence begins with two entries and a line that is not empty, and the
//! history keeps [`CAPACITY`] entries, so submissions also evict entries that
//! were deleted. The result of a submission is delivered at once and is
//! different from all others. Sequences with a common beginning share its run.
//!
//! The Scratchpad keeps a stack for the edits and lists of deletions. The
//! model has one list of changes with the times when they were made and undone,
//! which it writes anew from the operations for each comparison.

mod support;

use std::thread;

use kosmo_jobs::controllable::Gate;
use kosmo_jobs::{Limits, Operation};
use kosmo_math_model::Item;
use kosmo_scratchpad::{Change, GroupId, Prepared, Scratchpad, UndoOutcome};
use support::{Checked, Core, text, value_of};

/// The number of operations of a sequence.
const LENGTH: usize = 6;

/// The entries that the history keeps in this test.
const CAPACITY: usize = 3;

/// The submissions before the first operation.
const FIRST: usize = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
    /// Types the number of operations before it, as a step of its own.
    Edit,
    /// Submits the line and delivers the result.
    Submit,
    /// Deletes the newest entry of the history, if there is one.
    Delete,
    Clear,
    Undo,
    Redo,
}

const OPS: [Op; 6] = [
    Op::Edit,
    Op::Submit,
    Op::Delete,
    Op::Clear,
    Op::Undo,
    Op::Redo,
];

/// What an undo or a redo changes, with the number of a submission in place of
/// its identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Next {
    Edit,
    Deletion(usize),
    Clearing(usize),
}

/// What the test compares after each operation.
#[derive(Debug, PartialEq, Eq)]
struct State {
    /// The entries of the history: the number of the submission, its line and
    /// the version of the line, and its result.
    entries: Vec<(usize, String, u64, String)>,
    line: String,
    version: u64,
    undo: Option<Next>,
    redo: Option<Next>,
}

/// The result of submission `of`.
fn result(of: usize) -> String {
    format!("{of}.5")
}

/// A change in the model.
struct Made {
    /// The submissions whose entries it took out of the history, or none for
    /// an edit.
    entries: Vec<usize>,
    clearing: bool,
    /// When it was made: the number of operations before it.
    made: usize,
    /// When it was undone, unless it stands.
    undone: Option<usize>,
}

/// The reference model.
struct Model {
    /// The lines that were submitted, with their versions.
    submitted: Vec<(String, u64)>,
    changes: Vec<Made>,
    version: u64,
    /// When the last submission was made.
    accepted: Option<usize>,
    /// When the last operation was made that was a new change.
    new: Option<usize>,
}

impl Model {
    /// The state after `ops`.
    fn new(ops: &[Op]) -> Model {
        let mut model = Model {
            submitted: vec![("1".into(), 1), ("11".into(), 2)],
            changes: Vec::new(),
            version: 2,
            accepted: None,
            new: None,
        };
        for (now, op) in ops.iter().enumerate() {
            model.step(now, *op);
        }
        model
    }

    fn step(&mut self, now: usize, op: Op) {
        let entries = match op {
            Op::Undo => {
                if let Some(of) = self.undoes() {
                    self.changes[of].undone = Some(now);
                    self.version += u64::from(self.changes[of].entries.is_empty());
                }
                return;
            }
            Op::Redo => {
                if let Some(of) = self.redoes() {
                    self.changes[of].undone = None;
                    self.version += u64::from(self.changes[of].entries.is_empty());
                }
                return;
            }
            Op::Submit => {
                self.submitted.push((self.line(), self.version));
                self.accepted = Some(now);
                self.new = Some(now);
                return;
            }
            Op::Edit => {
                self.version += 1;
                Vec::new()
            }
            Op::Delete => self.history().last().copied().into_iter().collect(),
            Op::Clear => self.history(),
        };
        if op != Op::Edit && entries.is_empty() {
            return;
        }
        self.new = Some(now);
        self.changes.push(Made {
            entries,
            clearing: op == Op::Clear,
            made: now,
            undone: None,
        });
    }

    /// The line: what was typed before the first operation and by each edit
    /// that stands.
    fn line(&self) -> String {
        let edits = self.changes.iter().filter(|made| made.entries.is_empty());
        let stand = edits.filter(|made| made.undone.is_none());
        "11".chars()
            .chain(stand.filter_map(|made| char::from_digit(u32::try_from(made.made).ok()?, 10)))
            .collect()
    }

    /// Whether the entry of submission `of` was not evicted. An entry leaves
    /// the Scratchpad in no other way, so the newest ones are left.
    fn is_kept(&self, of: usize) -> bool {
        of + CAPACITY >= self.submitted.len()
    }

    /// The submissions in the history: those that are kept and that no change
    /// that stands took out.
    fn history(&self) -> Vec<usize> {
        let stand = || self.changes.iter().filter(|made| made.undone.is_none());
        (0..self.submitted.len())
            .filter(|of| self.is_kept(*of) && !stand().any(|made| made.entries.contains(of)))
            .collect()
    }

    /// What the change `made` is now, or none when nothing is left of it.
    fn names(&self, made: &Made) -> Option<Next> {
        let kept = made.entries.iter().filter(|of| self.is_kept(**of));
        match (kept.count(), made.clearing) {
            _ if made.entries.is_empty() => Some(Next::Edit),
            (0, _) => None,
            (count, true) => Some(Next::Clearing(count)),
            (_, false) => Some(Next::Deletion(made.entries[0])),
        }
    }

    /// The change that an undo takes back: the last edit that stands and was
    /// made after the last submission, or else the last deletion that stands.
    fn undoes(&self) -> Option<usize> {
        let last = |edit: bool| {
            self.changes.iter().rposition(|made| {
                let open = !edit || Some(made.made) > self.accepted;
                let left = self.names(made).is_some();
                made.entries.is_empty() == edit && open && left && made.undone.is_none()
            })
        };
        last(true).or_else(|| last(false))
    }

    /// The change that a redo makes again: the one that was undone last, unless
    /// there was a new change since.
    fn redoes(&self) -> Option<usize> {
        let undone = |made: &Made| made.undone.filter(|_| made.undone > self.new);
        let changes = 0..self.changes.len();
        let last = changes.max_by_key(|of| undone(&self.changes[*of]))?;
        undone(&self.changes[last]).map(|_| last)
    }

    fn state(&self) -> State {
        let entry = |of: usize| {
            let (line, version) = self.submitted[of].clone();
            (of, line, version, result(of))
        };
        let names = |of: usize| self.names(&self.changes[of]);
        State {
            entries: self.history().into_iter().map(entry).collect(),
            line: self.line(),
            version: self.version,
            undo: self.undoes().and_then(names),
            redo: self.redoes().and_then(names),
        }
    }
}

/// The Scratchpad after some operations.
#[derive(Clone)]
struct World {
    core: Core,
    pad: Scratchpad,
    groups: Vec<GroupId>,
    ops: Vec<Op>,
}

impl World {
    /// The Scratchpad before the first operation.
    fn new() -> Checked<World> {
        let pad = Scratchpad::new().with_history_capacity(CAPACITY);
        let mut world = World {
            core: Core::new()?,
            pad: pad.ok_or("no capacity")?,
            groups: Vec::new(),
            ops: Vec::new(),
        };
        for _ in 0..FIRST {
            world.pad.insert_text("1")?;
            world.submit()?;
        }
        assert_eq!(world.state()?, Model::new(&[]).state());
        Ok(world)
    }

    fn submit(&mut self) -> Checked {
        let limits = Limits::new();
        let session = self.core.session;
        let Prepared { group, pending } =
            self.pad
                .prepare(session, Operation::Eval, "", limits, None)?;
        let answer = (result(self.groups.len()), Gate::Finished);
        let job = self.core.submit(group, [answer])?[0];
        self.groups
            .push(self.pad.accept(pending, Ok(GroupId::new(job)))?);
        let delivery = self.pad.deliver(&self.core.end(job)?);
        assert_eq!(delivery.entry, self.groups.last().copied());
        Ok(())
    }

    /// Takes the step `op` and compares the state with the model.
    fn step(&mut self, op: Op) -> Checked {
        let outcome = |change: Option<Change>| match change {
            Some(_) => UndoOutcome::Applied,
            None => UndoOutcome::Empty,
        };
        match op {
            Op::Edit => self.pad.insert_text(&self.ops.len().to_string())?,
            Op::Submit => self.submit()?,
            Op::Delete => {
                if let Some(newest) = self.pad.history().last().map(|entry| entry.id()) {
                    assert!(self.pad.delete_entry(newest));
                }
            }
            Op::Clear => {
                let entries = self.pad.history().len();
                assert_eq!(self.pad.clear_history(), entries);
            }
            Op::Undo => {
                let expected = outcome(self.pad.next_undo());
                assert_eq!(self.pad.undo()?, expected);
            }
            Op::Redo => {
                let expected = outcome(self.pad.next_redo());
                assert_eq!(self.pad.redo()?, expected);
            }
        }
        self.ops.push(op);
        let expected = Model::new(&self.ops).state();
        assert_eq!(self.state()?, expected, "{:?}", self.ops);
        Ok(())
    }

    /// The number of the submission with the identity `id`.
    fn number(&self, id: GroupId) -> Checked<usize> {
        let found = self.groups.iter().position(|group| *group == id);
        Ok(found.ok_or("a group that was never submitted")?)
    }

    fn state(&self) -> Checked<State> {
        let mut entries = Vec::new();
        for entry in self.pad.history() {
            let items = entry.input().items().iter();
            let line = items.map(|item| match item {
                Item::Char(c) => *c,
                _ => '?',
            });
            let line = line.collect();
            let version = entry.versions().source.get();
            let shown = value_of(&self.pad, entry.id())?;
            entries.push((self.number(entry.id())?, line, version, shown));
        }
        let next = |change: Option<Change>| -> Checked<Option<Next>> {
            Ok(match change {
                None => None,
                Some(Change::Edit) => Some(Next::Edit),
                Some(Change::Deletion(id)) => Some(Next::Deletion(self.number(id)?)),
                Some(Change::Clearing(count)) => Some(Next::Clearing(count)),
                Some(other) => return Err(format!("an unknown change: {other:?}").into()),
            })
        };
        Ok(State {
            entries,
            line: text(&self.pad),
            version: self.pad.versions().source.get(),
            undo: next(self.pad.next_undo())?,
            redo: next(self.pad.next_redo())?,
        })
    }
}

/// Runs every sequence that begins with the operations of `world` and gives
/// their number.
fn run(world: &World) -> Checked<usize> {
    if world.ops.len() == LENGTH {
        return Ok(1);
    }
    let mut sequences = 0;
    for op in OPS {
        let mut next = world.clone();
        next.step(op)?;
        sequences += run(&next)?;
    }
    Ok(sequences)
}

#[test]
fn every_sequence_of_edits_deletions_undos_and_redos_is_that_of_the_model() {
    // The sequences of each first operation have a thread of their own.
    let count = |op| {
        let first = World::new().and_then(|mut world| world.step(op).map(|()| world));
        let ran = first.and_then(|world| run(&world));
        ran.map_err(|error| error.to_string())
    };
    let sequences: usize = thread::scope(|scope| {
        let ran = OPS.map(|op| scope.spawn(move || count(op)));
        ran.map(|ran| {
            ran.join()
                .expect("every state is that of the model")
                .unwrap()
        })
        .into_iter()
        .sum()
    });
    assert_eq!(sequences, 46_656);
}
