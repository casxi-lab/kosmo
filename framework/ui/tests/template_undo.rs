//! Undo of edits in two dimensions, with `kosmo_ui::UndoStack` over the states
//! of `kosmo_math_model::EditBuffer`: each edit of the structure is one step,
//! and undoing it brings back the same formula, cursor and selection. Thirteen
//! edits are made at every position of every formula of a bounded size, and
//! these and others follow one another at random.

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::thread;

use kosmo_math_model::{
    EditBuffer, EditState, Fragment, Item, NodeId, Rejected, Snapshot, Start, TemplateKind,
};
use kosmo_types::MonoTime;
use kosmo_ui::{DEFAULT_UNDO_BYTES, EditKind, UndoOutcome, UndoStack};

type Checked<T> = Result<T, Box<dyn Error + Send + Sync>>;

/// The formulas that are edited: the leaves `x` and `2`, a minus sign, a square
/// root and an absolute value over one formula, and the five binary operations,
/// an nth root and a piecewise value over two, nested up to three deep.
const FORMULAS: usize = 2 + 3 * 36 + 7 * 36 * 36;

/// The positions of all blocks of the formulas together.
const POSITIONS: usize = 110_338;

/// The edits at each position that change the content, those that only move the
/// cursor or do nothing, and those that are rejected.
const CHANGED: usize = 1_353_930;
const KEPT: usize = 742_492;
const REJECTED: usize = 0;

/// How many threads share the work of a test.
const WORKERS: usize = 4;

/// A formula as the keys that type it, which [`typed`] reads, and how tightly it
/// binds: 1 for a sum, 2 for a product, 3 for a minus sign and 4 for a single
/// operand, which every template is.
#[derive(Clone)]
struct Formula {
    keys: String,
    binds: u8,
}

impl Formula {
    fn one(keys: String) -> Formula {
        Formula { keys, binds: 4 }
    }

    /// The keys, in brackets when the formula binds less tightly than `least`.
    fn beside(&self, least: u8) -> String {
        if self.binds < least {
            format!("({})", self.keys)
        } else {
            self.keys.clone()
        }
    }

    /// The formula over this one and `right` that `sign` stands for.
    fn joined(&self, sign: char, right: &Formula) -> Formula {
        let (one, two) = (&self.keys, &right.keys);
        let (keys, binds) = match sign {
            // The fraction takes in the brackets of its numerator.
            '/' => (format!("({one})/{two}→"), 4),
            '^' => (format!("{}^{two}→", self.beside(4)), 4),
            // The cursor starts in the radicand and in the condition, and the
            // degree and the first value are to the left of them.
            'N' => (format!("N←{two}→{one}→"), 4),
            'P' => (format!("P←{one}→x>0→{two}→"), 4),
            '*' => (format!("{}*{}", self.beside(2), right.beside(3)), 2),
            _ => (format!("{}{sign}{}", self.beside(1), right.beside(2)), 1),
        };
        Formula { keys, binds }
    }
}

/// The keys of the formulas. Brackets stand only where they are needed.
fn formulas() -> Vec<String> {
    let leaves = ["x", "2"].map(|leaf| Formula::one(leaf.to_owned()));
    let mut formulas = leaves.to_vec();
    for _ in 0..2 {
        let mut deeper = leaves.to_vec();
        for one in &formulas {
            deeper.push(Formula {
                keys: format!("-{}", one.beside(3)),
                binds: 3,
            });
            for key in ['S', 'A'] {
                deeper.push(Formula::one(format!("{key}{}→", one.keys)));
            }
            for sign in ['+', '-', '*', '/', '^', 'N', 'P'] {
                deeper.extend(formulas.iter().map(|two| one.joined(sign, two)));
            }
        }
        formulas = deeper;
    }
    formulas.into_iter().map(|formula| formula.keys).collect()
}

/// A line in which `keys` were typed, with `←` and `→` for the arrow keys, and
/// `S`, `N`, `A` and `P` for what inserts a square root, an nth root, an
/// absolute value and a piecewise value.
fn typed(keys: &str) -> Result<EditBuffer, Rejected> {
    let mut line = EditBuffer::new();
    for key in keys.chars() {
        match key {
            '←' => line.move_left(),
            '→' => line.move_right(),
            'S' => line.insert_template(TemplateKind::SquareRoot)?,
            'N' => line.insert_template(TemplateKind::NthRoot)?,
            'A' => line.insert_template(TemplateKind::Absolute)?,
            'P' => line.insert_template(TemplateKind::Piecewise)?,
            key => line.type_char(key)?,
        }
    }
    Ok(line)
}

/// What some of the edits insert.
struct Copies {
    read: Snapshot,
    fragment: Snapshot,
}

impl Copies {
    fn new() -> Checked<Copies> {
        let read = "piecewise(x>1, rootn(x, 3), abs(x))+sqrt(1/2)^2";
        let read = Snapshot::read_templates(read, Start::Input)?;
        Ok(Copies {
            read: read.ok_or("the text is no formula")?,
            fragment: typed("1+x/2→^3→*S4→-N←3→8→+A5→+P←6→x>0→7→")?.snapshot(),
        })
    }
}

/// An edit: what is selected before it, what it does and how it is recorded
/// when it only types or deletes characters.
type Edit = (
    &'static str,
    fn(&mut EditBuffer),
    fn(&mut EditBuffer, &Copies) -> Result<(), Rejected>,
    EditKind,
);

const fn nothing(_: &mut EditBuffer) {}

/// The edits, first those that are made at every position of every formula. The
/// others only come up among the random ones.
const EDITS: [Edit; 25] = {
    use EditKind::{Atomic, DeleteBackward, DeleteForward, InsertChar};
    [
        ("type 1", nothing, |line, _| line.type_char('1'), InsertChar),
        ("type (", nothing, |line, _| line.type_char('('), InsertChar),
        ("type )", nothing, |line, _| line.type_char(')'), InsertChar),
        ("type ,", nothing, |line, _| line.type_char(','), InsertChar),
        ("type /", nothing, |line, _| line.type_char('/'), InsertChar),
        ("type ^", nothing, |line, _| line.type_char('^'), InsertChar),
        (
            "extend to the left and type /",
            EditBuffer::extend_left,
            |line, _| line.type_char('/'),
            InsertChar,
        ),
        (
            "insert an nth root",
            nothing,
            |line, _| line.insert_template(TemplateKind::NthRoot),
            Atomic,
        ),
        (
            "extend to the right and insert a piecewise value",
            EditBuffer::extend_right,
            |line, _| line.insert_template(TemplateKind::Piecewise),
            Atomic,
        ),
        (
            "delete backward",
            nothing,
            |line, _| line.delete_backward(),
            DeleteBackward,
        ),
        (
            "delete forward",
            nothing,
            |line, _| line.delete_forward(),
            DeleteForward,
        ),
        (
            "insert a fragment",
            nothing,
            |line, copies| line.insert_fragment(&copies.fragment, copies.fragment.line()),
            Atomic,
        ),
        // Those that only come up at random.
        ("type x", nothing, |line, _| line.type_char('x'), InsertChar),
        ("type -", nothing, |line, _| line.type_char('-'), InsertChar),
        (
            "insert a fraction",
            nothing,
            |line, _| line.insert_template(TemplateKind::Fraction),
            Atomic,
        ),
        (
            "insert a superscript",
            nothing,
            |line, _| line.insert_template(TemplateKind::Superscript),
            Atomic,
        ),
        (
            "insert a square root",
            nothing,
            |line, _| line.insert_template(TemplateKind::SquareRoot),
            Atomic,
        ),
        (
            "extend to the left and insert an absolute value",
            EditBuffer::extend_left,
            |line, _| line.insert_template(TemplateKind::Absolute),
            Atomic,
        ),
        (
            "extend to the left and type ^",
            EditBuffer::extend_left,
            |line, _| line.type_char('^'),
            InsertChar,
        ),
        (
            "extend to the right and insert a fraction",
            EditBuffer::extend_right,
            |line, _| line.insert_template(TemplateKind::Fraction),
            Atomic,
        ),
        (
            "extend to the right and insert a superscript",
            EditBuffer::extend_right,
            |line, _| line.insert_template(TemplateKind::Superscript),
            Atomic,
        ),
        (
            "extend to the left and delete",
            EditBuffer::extend_left,
            |line, _| line.delete_backward(),
            DeleteBackward,
        ),
        (
            "insert characters",
            nothing,
            |line, _| line.insert_text("2+x"),
            Atomic,
        ),
        (
            "insert a text that is read into templates",
            nothing,
            |line, copies| line.insert_fragment(&copies.read, copies.read.line()),
            Atomic,
        ),
        ("clear", nothing, |line, _| line.clear(), Atomic),
    ]
};

/// How many of the edits are made at every position; [`make_a_function`] is one
/// more.
const EDITS_EVERYWHERE: usize = 12;

type Move = (&'static str, fn(&mut EditBuffer));

/// What only moves the cursor or the ends of the selection, first what is done
/// at every position of every formula.
const MOVES: [Move; 9] = [
    ("left", EditBuffer::move_left),
    ("right", EditBuffer::move_right),
    ("extend to the left", EditBuffer::extend_left),
    ("extend to the right", EditBuffer::extend_right),
    ("previous hole", |line| {
        line.move_to_previous_hole(Start::Input);
    }),
    ("next hole", |line| {
        line.move_to_next_hole(Start::Input);
    }),
    ("start", EditBuffer::move_to_start),
    ("end", EditBuffer::move_to_end),
    ("select all", EditBuffer::select_all),
];

/// How many of the moves are made at every position.
const MOVES_EVERYWHERE: usize = 6;

/// The state of a line before a step of its undo history and after it.
type Step = (EditState, EditState);

/// What types the name of a function and its bracket.
const FUNCTIONS: [&str; 4] = ["sqrt(", "rootn(", "abs(", "piecewise("];

/// The line and its undo history, which records an edit as the Scratchpad does.
struct Editor {
    line: EditBuffer,
    undo: UndoStack<EditState>,
}

impl Editor {
    fn new(line: EditBuffer) -> Editor {
        let undo = UndoStack::new().with_byte_limit(DEFAULT_UNDO_BYTES, EditState::bytes);
        Editor { line, undo }
    }

    fn edit(
        &mut self,
        kind: EditKind,
        time: MonoTime,
        edit: impl FnOnce(&mut EditBuffer) -> Result<(), Rejected>,
    ) -> Result<(), Rejected> {
        let (before, version) = (self.line.state(), self.line.version());
        edit(&mut self.line)?;
        let after = self.line.state();
        if self.line.version() != version {
            let kind = if before.only_types_to(&after) {
                kind
            } else {
                EditKind::Atomic
            };
            self.undo.record(before, after, kind, time);
        } else if after != before {
            self.undo.close_group();
        }
        Ok(())
    }

    /// Types `keys` without a pause between them, where a `(` completes the name
    /// of a function, and gives the new steps.
    fn type_keys(&mut self, keys: &str, time: MonoTime) -> Result<Vec<Step>, Rejected> {
        let mut steps: Vec<Step> = Vec::new();
        for key in keys.chars() {
            for completes in [false, true] {
                if completes && (key != '(' || self.line.typed_function().is_none()) {
                    break;
                }
                let (before, count) = (self.line.state(), self.undo.undo_len());
                if completes {
                    self.edit(EditKind::Atomic, time, EditBuffer::complete_function)?;
                } else {
                    self.edit(EditKind::InsertChar, time, |line| line.type_char(key))?;
                }
                let after = self.line.state();
                if self.undo.undo_len() > count {
                    steps.push((before, after));
                } else if let Some(last) = steps.last_mut() {
                    last.1 = after;
                }
            }
        }
        Ok(steps)
    }

    fn undo(&mut self) -> Result<UndoOutcome, Rejected> {
        let line = &mut self.line;
        self.undo.undo(|state| line.restore(state).map(|_| ()))
    }

    fn redo(&mut self) -> Result<UndoOutcome, Rejected> {
        let line = &mut self.line;
        self.undo.redo(|state| line.restore(state).map(|_| ()))
    }
}

/// The templates in all blocks of a formula.
fn templates(formula: &Snapshot) -> BTreeSet<NodeId> {
    let mut templates = BTreeSet::new();
    let mut left = vec![formula.content()];
    while let Some(block) = left.pop() {
        for item in block.items() {
            if let Item::Template(template, _) = *item {
                templates.insert(template);
                left.extend(block.slots(template));
            }
        }
    }
    templates
}

/// How many edits changed the content, kept it and were rejected.
type Outcomes = [usize; 3];

/// Makes `edit` at a place and undoes and redoes it.
fn make(start: &EditBuffer, (name, select, edit, kind): Edit, copies: &Copies) -> Outcomes {
    let mut editor = Editor::new(start.clone());
    select(&mut editor.line);
    let (before, content) = (editor.line.state(), editor.line.snapshot());
    let version = content.version().get();
    let made = editor.edit(kind, MonoTime::ZERO, |line| edit(line, copies));
    let after = editor.line.state();
    if editor.line.version().get() == version {
        // The content and its version are the same, and there is no step.
        assert_eq!(editor.line.snapshot(), content, "{name}: {before:?}");
        assert_eq!(editor.undo.undo_len(), 0, "{name}: {before:?}");
        return if made.is_ok() {
            [0, 1, 0]
        } else {
            assert_eq!(after, before, "{name}");
            [0, 0, 1]
        };
    }
    assert_eq!(made, Ok(()), "{name}: {before:?}");
    assert_eq!(editor.line.version().get(), version + 1, "{name}");
    assert_eq!(editor.undo.undo_len(), 1, "{name}: {before:?}");
    assert_eq!(after.selection(), None, "{name}: {before:?}");
    if editor.undo.is_group_open() {
        // What follows can merge with it, so it has made and removed no template.
        let after = templates(&editor.line.snapshot());
        assert_eq!(after, templates(&content), "{name}: {before:?}");
    }
    // The formula with its identities, the cursor and the selection.
    assert_eq!(editor.undo(), Ok(UndoOutcome::Applied));
    assert_eq!(editor.line.state(), before, "{name}");
    assert_eq!(editor.line.version().get(), version + 2, "{name}");
    assert_eq!(editor.redo(), Ok(UndoOutcome::Applied));
    assert_eq!(editor.line.state(), after, "{name}: {before:?}");
    assert_eq!(editor.line.version().get(), version + 3, "{name}");
    [1, 0, 0]
}

/// Types `abs(` at a place, and undoes and redoes it. The template is a step of
/// its own, unless a name directly before the place makes it another name.
fn make_a_function(start: &EditBuffer) -> Checked<()> {
    let mut editor = Editor::new(start.clone());
    let steps = editor.type_keys("abs(", MonoTime::ZERO)?;
    let version = start.version().get();
    let edits = "abs(".len() + steps.len() - 1;
    assert_eq!(editor.line.version().get(), version + edits as u64);
    let cursor = start.cursor();
    let [(before, characters), template @ ..] = steps.as_slice() else {
        return Err("no step".into());
    };
    assert_eq!(before, &start.state());
    assert_eq!(characters.cursor().block, cursor.block, "{before:?}");
    assert_eq!(characters.cursor().index, cursor.index + 4, "{before:?}");
    // `x` is the only name in the formulas.
    let line = start.snapshot();
    let before_it = (cursor.index > 0)
        .then(|| Fragment::new(cursor.block, cursor.index - 1..cursor.index))
        .flatten()
        .and_then(|item| line.items_of(item));
    let continues_a_name = before_it == Some(&[Item::Char('x')]);
    assert_eq!(template.is_empty(), continues_a_name, "{before:?}");
    if let [(_, template)] = template {
        // The cursor is in the slot of a new template.
        assert!(template.cursor().block.get() > start.cursor().block.get());
    }
    for (step, (before, _)) in steps.iter().enumerate().rev() {
        assert_eq!(editor.undo(), Ok(UndoOutcome::Applied));
        assert_eq!(&editor.line.state(), before);
        assert_eq!(editor.undo.undo_len(), step);
        // Undoing it leaves the characters, which can be completed again.
        assert_eq!(editor.line.typed_function().is_some(), step == 1);
    }
    for (_, after) in &steps {
        assert_eq!(editor.redo(), Ok(UndoOutcome::Applied));
        assert_eq!(&editor.line.state(), after);
    }
    Ok(())
}

/// Makes the first of the edits and of the moves at every position of
/// `formulas`. Gives the number of positions and the outcomes.
fn edit_everywhere<'a>(formulas: impl Iterator<Item = &'a String>) -> Checked<(usize, Outcomes)> {
    let copies = Copies::new()?;
    let mut positions = 0;
    let mut outcomes = [0; 3];
    for keys in formulas {
        let mut line = typed(keys)?;
        let end = line.cursor();
        line.move_to_start();
        loop {
            positions += 1;
            for &edit in &EDITS[..EDITS_EVERYWHERE] {
                let made = make(&line, edit, &copies);
                for (all, one) in outcomes.iter_mut().zip(made) {
                    *all += one;
                }
            }
            make_a_function(&line)?;
            outcomes[0] += 1;
            for (name, go) in &MOVES[..MOVES_EVERYWHERE] {
                let mut moved = line.clone();
                go(&mut moved);
                assert_eq!(moved.snapshot(), line.snapshot(), "{name}: {keys}");
                outcomes[1] += 1;
            }
            if line.cursor() == end {
                break;
            }
            line.move_right();
        }
    }
    Ok((positions, outcomes))
}

#[test]
fn every_edit_at_every_position_of_a_small_formula_is_undone() {
    let formulas = formulas();
    let different: BTreeSet<_> = formulas.iter().collect();
    assert_eq!((formulas.len(), different.len()), (FORMULAS, FORMULAS));
    assert_eq!(FORMULAS, 9_182);
    let mut positions = 0;
    let mut outcomes = [0; 3];
    thread::scope(|scope| {
        // The later formulas are the larger ones, so each worker takes some of
        // every size.
        let workers: Vec<_> = (0..WORKERS)
            .map(|worker| {
                let part = formulas.iter().skip(worker).step_by(WORKERS);
                scope.spawn(move || edit_everywhere(part))
            })
            .collect();
        for worker in workers {
            let (places, made) = worker.join().unwrap().unwrap();
            positions += places;
            for (all, one) in outcomes.iter_mut().zip(made) {
                *all += one;
            }
        }
    });
    assert_eq!(positions, POSITIONS);
    assert_eq!(outcomes, [CHANGED, KEPT, REJECTED]);
    let groups = POSITIONS * (EDITS_EVERYWHERE + 1 + MOVES_EVERYWHERE);
    assert_eq!(outcomes.iter().sum::<usize>(), groups);
    assert_eq!(groups, 2_096_422);
}

const SEED: u64 = 0x6b6f_736d_6f03_0001;
const SEQUENCES: u64 = 10_000;
const STEPS: usize = 40;

struct SplitMix64(u64);

impl SplitMix64 {
    fn below(&mut self, bound: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) % bound as u64) as usize
    }
}

/// Checks that the line leads to all that it holds, and that the cursor and
/// the selection stand in it.
fn check_line(line: &EditBuffer) {
    let snapshot = line.snapshot();
    let mut identities = BTreeSet::new();
    let mut blocks = BTreeMap::new();
    let (mut items, mut templates) = (0, 0);
    let mut left = vec![snapshot.content()];
    while let Some(block) = left.pop() {
        assert!(identities.insert(block.block()));
        blocks.insert(block.block(), block.items().len());
        items += block.items().len();
        for item in block.items() {
            if let Item::Template(template, kind) = *item {
                assert!(identities.insert(template));
                templates += 1;
                let around = left.len();
                left.extend(block.slots(template));
                assert_eq!(left.len() - around, kind.slots().len());
            }
        }
    }
    // The state counts all that its tables hold, so they hold no other item and
    // no other template.
    let state = line.state();
    assert_eq!(state.bytes(), 64 + 16 * items + 64 * templates);
    let cursor = line.cursor();
    assert!(cursor.index <= blocks[&cursor.block]);
    if let Some(selection) = line.selection() {
        let anchor = selection.anchor();
        assert_eq!((selection.active(), anchor.block), (cursor, cursor.block));
        assert!(anchor.index <= blocks[&anchor.block] && anchor != cursor);
    }
    // It is within the limits, or a new line would not take it.
    assert_eq!(EditBuffer::new().restore(&state), Ok(items > 0));
}

/// Makes random edits, one second after the other, so that no two of them
/// become one step. `before` and `after` hold what undo and redo have to give.
fn edit_at_random(seed: u64, formulas: &[String], copies: &Copies) -> Checked<Outcomes> {
    let mut random = SplitMix64(seed);
    let mut editor = Editor::new(typed(&formulas[random.below(formulas.len())])?);
    let mut outcomes = [0; 3];
    let mut done: Vec<Step> = Vec::new();
    let mut undone: Vec<Step> = Vec::new();
    for step in 0..STEPS {
        let (state, version) = (editor.line.state(), editor.line.version());
        let choice = random.below(EDITS.len() + MOVES.len() + 3);
        let time = MonoTime::from_nanos(step as u64 * 1_000_000_000);
        let mut most_edits = 1;
        if let Some(&(name, select, edit, kind)) = EDITS.get(choice) {
            select(&mut editor.line);
            let before = editor.line.state();
            let made = editor.edit(kind, time, |line| edit(line, copies));
            let after = editor.line.state();
            if editor.line.version() != version {
                assert_eq!(made, Ok(()), "{name}");
                outcomes[0] += 1;
                done.push((before, after));
                undone.clear();
            } else if made.is_ok() {
                outcomes[1] += 1;
            } else {
                assert_eq!(after, before, "{name}");
                outcomes[2] += 1;
            }
        } else if let Some((_, go)) = MOVES.get(choice - EDITS.len()) {
            go(&mut editor.line);
            assert_eq!(editor.line.version(), version);
        } else if choice == EDITS.len() + MOVES.len() + 2 {
            let function = FUNCTIONS[random.below(FUNCTIONS.len())];
            most_edits = function.len() as u64 + 1;
            done.extend(editor.type_keys(function, time)?);
            undone.clear();
            outcomes[0] += 1;
        } else {
            let undoes = choice == EDITS.len() + MOVES.len();
            let (from, to) = if undoes {
                (&mut done, &mut undone)
            } else {
                (&mut undone, &mut done)
            };
            let outcome = if undoes { editor.undo() } else { editor.redo() };
            if let Some((before, after)) = from.pop() {
                assert_eq!(outcome, Ok(UndoOutcome::Applied));
                let given = if undoes { &before } else { &after };
                assert_eq!(&editor.line.state(), given);
                to.push((before, after));
            } else {
                assert_eq!(outcome, Ok(UndoOutcome::Empty));
                assert_eq!(editor.line.state(), state);
            }
        }
        assert_eq!(editor.undo.undo_len(), done.len());
        assert_eq!(editor.undo.redo_len(), undone.len());
        let grown = editor.line.version().get() - version.get();
        assert!(grown <= most_edits);
        check_line(&editor.line);
    }
    Ok(outcomes)
}

#[test]
fn random_edits_leave_no_dangling_identity_and_a_valid_cursor() {
    let formulas = formulas();
    let mut outcomes = [0; 3];
    thread::scope(|scope| {
        let workers: Vec<_> = (0..WORKERS as u64)
            .map(|worker| {
                let formulas = &formulas;
                scope.spawn(move || -> Checked<Outcomes> {
                    let copies = Copies::new()?;
                    let mut outcomes = [0; 3];
                    for sequence in (worker..SEQUENCES).step_by(WORKERS) {
                        let seed = SEED.wrapping_add(sequence.wrapping_mul(0x1000_0001));
                        let made = edit_at_random(seed, formulas, &copies)?;
                        for (all, one) in outcomes.iter_mut().zip(made) {
                            *all += one;
                        }
                    }
                    Ok(outcomes)
                })
            })
            .collect();
        for worker in workers {
            for (all, one) in outcomes.iter_mut().zip(worker.join().unwrap().unwrap()) {
                *all += one;
            }
        }
    });
    // Each outcome came up often enough to be checked.
    assert!(outcomes[0] > 200_000, "{outcomes:?}");
    assert!(outcomes[1] > 5_000, "{outcomes:?}");
    assert!(outcomes[2] > 300, "{outcomes:?}");
}

/// Types `keys` at intervals of 10 ms, with `<` for Backspace, and gives the
/// number of undo steps after each.
fn steps_after(keys: &str) -> Result<Vec<usize>, Rejected> {
    let mut editor = Editor::new(EditBuffer::new());
    let mut steps = Vec::new();
    for (key, turn) in keys.chars().zip(1..) {
        let time = MonoTime::from_nanos(turn * 10_000_000);
        match key {
            '>' => {
                editor.line.move_right();
                editor.undo.close_group();
            }
            '<' => editor.edit(EditKind::DeleteBackward, time, EditBuffer::delete_backward)?,
            key => _ = editor.type_keys(key.encode_utf8(&mut [0; 4]), time)?,
        }
        steps.push(editor.undo.undo_len());
    }
    Ok(steps)
}

#[test]
fn only_characters_beside_each_other_become_one_step() {
    let steps = |keys| steps_after(keys).unwrap();
    // Characters in a slot are one step, and the fraction is another.
    assert_eq!(steps("12/34"), [1, 1, 2, 3, 3]);
    // Moving the cursor starts a new step.
    assert_eq!(steps("1/2>+3"), [1, 2, 3, 3, 4, 4]);
    // So does a bracket that leaves the slot, and what follows it.
    assert_eq!(steps("(1/2)+"), [1, 1, 2, 3, 4, 5]);
    // The bracket after the name of a function completes a step, and the template
    // is one. A `)` that only moves the cursor out ends the step of `x`.
    assert_eq!(steps("abs(x)2"), [1, 1, 1, 2, 3, 3, 4]);
    // Taking a fraction apart does not merge with the deletions around it: `2`
    // goes, then the fraction, then `1`.
    assert_eq!(steps("1/2<<<"), [1, 2, 3, 4, 5, 6]);
    // Backspace that only goes into the fraction ends the deletion of `xy`.
    assert_eq!(steps("1/23>xy<<<<<"), [1, 2, 3, 3, 3, 4, 4, 5, 5, 5, 6, 6]);
}

#[test]
fn undo_brings_identities_back_and_new_ones_are_never_used_twice() {
    let template = |line: &EditBuffer| match line.items() {
        [Item::Template(template, _)] => *template,
        items => panic!("{items:?} is no fraction"),
    };
    let insert = |editor: &mut Editor| {
        let edit = |line: &mut EditBuffer| line.insert_template(TemplateKind::Fraction);
        editor.edit(EditKind::Atomic, MonoTime::ZERO, edit).unwrap();
        template(&editor.line)
    };
    let mut editor = Editor::new(EditBuffer::new());
    let first = insert(&mut editor);
    let slot = editor.line.cursor().block;
    editor.undo().unwrap();
    editor.redo().unwrap();
    assert_eq!(template(&editor.line), first);
    assert_eq!(editor.line.cursor().block, slot);
    editor.undo().unwrap();
    let second = insert(&mut editor);
    // The first took one identity and two for its slots.
    assert_eq!(second.get(), first.get() + 3);
    assert_eq!(editor.line.cursor().block.get(), slot.get() + 3);
}
