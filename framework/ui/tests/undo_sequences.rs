//! Seeded random edit sequences and numbered one-line editing undo/redo
//! contract tests pairing `kosmo_ui::UndoStack` with
//! `kosmo_math_model::EditBuffer`.

use kosmo_math_model::{
    EditBuffer, EditState, Fragment, Item, MAX_INSERT_BYTES, MAX_ITEMS, MAX_PARSE_DEPTH, Rejected,
    Snapshot,
};
use kosmo_types::{Epoch, FocusGen, HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet, MonoTime};
use kosmo_ui::{
    App, Context, Control, DEFAULT_UNDO_DEPTH, DrawContext, EditKind, Event, Handling, Input,
    JobPort, Key, Kind, Message, Out, Phase, Runtime, Stamp, SurfaceId, UNDO_GROUP_WINDOW_NS,
    UndoOutcome, UndoStack, View,
};

/// Fixed seed for the random undo/redo property test.
const SEED: u64 = 0x6b6f_736d_6f02_0001;

/// Number of seeded sequences.
const SEQUENCES: u64 = 1_000;

/// Maximum editing steps per sequence.
const MAX_STEPS: usize = 64;

/// Characters of the one-line editing character set.
const CHARACTER_SET: &str =
    "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ_.+-*/^() ";

/// Characters outside the character set for rejection checks.
const OUTSIDE: [char; 6] = [',', '=', '\t', '\n', '□', 'λ'];

struct SplitMix64 {
    seed: u64,
    state: u64,
    drawn: u64,
}

impl SplitMix64 {
    fn new(seed: u64) -> SplitMix64 {
        SplitMix64 {
            seed,
            state: seed,
            drawn: 0,
        }
    }

    fn next(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        self.drawn += 1;
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn below(&mut self, bound: usize) -> usize {
        if bound == 0 {
            0
        } else {
            (self.next() % (bound as u64)) as usize
        }
    }

    fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }

    fn character(&mut self) -> char {
        if self.one_in(10) {
            OUTSIDE[self.below(OUTSIDE.len())]
        } else {
            let bytes = CHARACTER_SET.as_bytes();
            bytes[self.below(bytes.len())] as char
        }
    }

    fn short_text(&mut self) -> String {
        let bytes = CHARACTER_SET.as_bytes();
        let len = self.below(7);
        let mut out: String = (0..len)
            .map(|_| bytes[self.below(bytes.len())] as char)
            .collect();
        if self.one_in(12) {
            out.push(OUTSIDE[self.below(OUTSIDE.len())]);
        }
        out
    }
}

impl Drop for SplitMix64 {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!(
                "random undo sequence: seed {:#x}, failure after {} values were drawn",
                self.seed, self.drawn
            );
        }
    }
}

fn text_of(buffer: &EditBuffer) -> String {
    buffer
        .items()
        .iter()
        .filter_map(|item| match *item {
            Item::Char(c) => Some(c),
            _ => None,
        })
        .collect()
}

fn ms(n: u64) -> MonoTime {
    MonoTime::from_nanos(n * 1_000_000)
}

/// Applies a content-mutating edit to `buffer` and records it in `stack` only
/// when the content actually changed.
fn record_edit(
    buffer: &mut EditBuffer,
    stack: &mut UndoStack<EditState>,
    kind: EditKind,
    time: MonoTime,
    op: impl FnOnce(&mut EditBuffer) -> Result<(), Rejected>,
) -> Result<(), Rejected> {
    let before = buffer.state();
    let before_version = buffer.version();
    let had_selection = buffer.selection().is_some();
    op(buffer)?;
    if buffer.version() != before_version {
        let effective = if had_selection {
            EditKind::Atomic
        } else {
            kind
        };
        stack.record(before, buffer.state(), effective, time);
    }
    Ok(())
}

/// Runs one seeded random sequence and returns its complete `SourceVersion`
/// trace across all edits, `n` undos and `n` redos.
fn run_seeded_sequence(seed: u64, sample_snapshot: &Snapshot) -> Result<Vec<u64>, Rejected> {
    let mut rng = SplitMix64::new(seed);
    let mut buffer = EditBuffer::new();
    let mut stack: UndoStack<EditState> = UndoStack::new();
    let mut now_ns: u64 = 1_000_000;
    let mut versions: Vec<u64> = vec![buffer.version().get()];

    // Mirror of every `(before, after)` group retained in `stack`, so every
    // single undo and redo step is checked for exact items, cursor and selection.
    let mut mirror: Vec<(EditState, EditState)> = Vec::new();

    let steps = 1 + rng.below(MAX_STEPS);
    for _ in 0..steps {
        // Advance the fake clock either inside (<= 500 ms) or past (> 500 ms) the window.
        let dt_ms = if rng.one_in(3) {
            501 + rng.below(400) as u64
        } else {
            rng.below(500) as u64
        };
        now_ns += dt_ms * 1_000_000;
        let now = MonoTime::from_nanos(now_ns);

        let before_stack_len = stack.undo_len();
        let before_state = buffer.state();
        let before_version = buffer.version();

        let _ = match rng.below(14) {
            0 => record_edit(&mut buffer, &mut stack, EditKind::InsertChar, now, |b| {
                b.insert_char(rng.character())
            }),
            1 => record_edit(&mut buffer, &mut stack, EditKind::Atomic, now, |b| {
                b.insert_text(&rng.short_text())
            }),
            2 => record_edit(
                &mut buffer,
                &mut stack,
                EditKind::DeleteBackward,
                now,
                EditBuffer::delete_backward,
            ),
            3 => record_edit(
                &mut buffer,
                &mut stack,
                EditKind::DeleteForward,
                now,
                EditBuffer::delete_forward,
            ),
            4 => record_edit(
                &mut buffer,
                &mut stack,
                EditKind::Atomic,
                now,
                EditBuffer::clear,
            ),
            5 => record_edit(&mut buffer, &mut stack, EditKind::Atomic, now, |b| {
                let bound = sample_snapshot.items().len() + 2;
                let (a, c) = (rng.below(bound), rng.below(bound));
                match Fragment::new(sample_snapshot.root(), a.min(c)..a.max(c)) {
                    Some(fragment) => b.insert_fragment(sample_snapshot, fragment),
                    None => Ok(()),
                }
            }),
            6 => {
                buffer.move_left();
                stack.close_group();
                Ok(())
            }
            7 => {
                buffer.move_right();
                stack.close_group();
                Ok(())
            }
            8 => {
                buffer.move_to_start();
                stack.close_group();
                Ok(())
            }
            9 => {
                buffer.move_to_end();
                stack.close_group();
                Ok(())
            }
            10 => {
                buffer.extend_left();
                stack.close_group();
                Ok(())
            }
            11 => {
                buffer.extend_right();
                stack.close_group();
                Ok(())
            }
            12 => {
                buffer.select_all();
                stack.close_group();
                Ok(())
            }
            _ => {
                // Explicit boundary such as focus loss.
                stack.close_group();
                Ok(())
            }
        };

        versions.push(buffer.version().get());

        if buffer.version() != before_version {
            let after_state = buffer.state();
            if stack.undo_len() > before_stack_len {
                mirror.push((before_state, after_state));
            } else if let Some(last) = mirror.last_mut() {
                // Merged into the active group: keep original `before`, update `after`.
                last.1 = after_state;
            }
        }
    }

    // With <= 64 steps and capacity 100, no eviction occurred during this run.
    assert_eq!(mirror.len(), stack.undo_len());
    let final_items = buffer.items().to_vec();
    let final_root = buffer.root();
    let group_count = stack.undo_len();
    let n = if group_count == 0 {
        0
    } else {
        1 + rng.below(group_count)
    };

    // Undo `n` times: verify exact structure, cursor and selection against
    // every group's captured `before` state, and monotonic SourceVersion.
    for step in 0..n {
        let v_before = buffer.version().get();
        let items_before = buffer.items().to_vec();
        let outcome = stack.undo(|state| buffer.restore(state).map(|_| ()))?;
        assert_eq!(outcome, UndoOutcome::Applied);
        let expected_delta = u64::from(buffer.items() != items_before.as_slice());
        assert_eq!(buffer.version().get(), v_before + expected_delta);
        assert_eq!(buffer.root(), final_root);
        versions.push(buffer.version().get());

        let idx = group_count - 1 - step;
        assert_eq!(buffer.state(), mirror[idx].0);
    }

    // Redo `n` times: verify exact structure, cursor and selection against
    // every group's captured `after` state, and monotonic SourceVersion.
    for step in 0..n {
        let v_before = buffer.version().get();
        let items_before = buffer.items().to_vec();
        let outcome = stack.redo(|state| buffer.restore(state).map(|_| ()))?;
        assert_eq!(outcome, UndoOutcome::Applied);
        let expected_delta = u64::from(buffer.items() != items_before.as_slice());
        assert_eq!(buffer.version().get(), v_before + expected_delta);
        assert_eq!(buffer.root(), final_root);
        versions.push(buffer.version().get());

        let idx = group_count - n + step;
        assert_eq!(buffer.state(), mirror[idx].1);
    }

    if n > 0 {
        assert_eq!(buffer.items(), final_items.as_slice());
        assert_eq!(buffer.root(), final_root);
        assert_eq!(buffer.state(), mirror[group_count - 1].1);
    }

    Ok(versions)
}

#[test]
fn seeded_random_edit_sequences_roundtrip_undo_and_redo_deterministically() -> Result<(), Rejected>
{
    let mut sample = EditBuffer::new();
    sample.insert_text("x+1")?;
    let sample_snapshot = sample.snapshot();

    for seq in 0..SEQUENCES {
        let seed = SEED.wrapping_add(seq);
        let first_versions = run_seeded_sequence(seed, &sample_snapshot)?;
        // SourceVersion never decreases anywhere in the trace.
        assert!(first_versions.windows(2).all(|w| w[1] >= w[0]));
        // Running the same seed a second time produces the exact same version sequence.
        let second_versions = run_seeded_sequence(seed, &sample_snapshot)?;
        assert_eq!(first_versions, second_versions);
    }
    Ok(())
}

#[test]
fn all_six_mutating_operations_and_selection_replacement_undo_and_redo() {
    let mut other = EditBuffer::new();
    other.insert_text("x+1").unwrap();
    let snap = other.snapshot();

    let mut buffer = EditBuffer::new();
    let mut stack: UndoStack<EditState> = UndoStack::new();

    // 1. insert_char
    record_edit(&mut buffer, &mut stack, EditKind::InsertChar, ms(10), |b| {
        b.insert_char('2')
    })
    .unwrap();
    stack.close_group();
    // 2. insert_text
    record_edit(&mut buffer, &mut stack, EditKind::Atomic, ms(20), |b| {
        b.insert_text("*")
    })
    .unwrap();
    // 3. insert_fragment (triggers auto-bracketing: `2*(x+1)`)
    record_edit(&mut buffer, &mut stack, EditKind::Atomic, ms(30), |b| {
        b.insert_fragment(&snap, snap.line())
    })
    .unwrap();
    assert_eq!(text_of(&buffer), "2*(x+1)");
    // 4. delete_backward
    record_edit(
        &mut buffer,
        &mut stack,
        EditKind::DeleteBackward,
        ms(40),
        EditBuffer::delete_backward,
    )
    .unwrap();
    assert_eq!(text_of(&buffer), "2*(x+1");
    // 5. move + delete_forward
    buffer.move_to_start();
    stack.close_group();
    record_edit(
        &mut buffer,
        &mut stack,
        EditKind::DeleteForward,
        ms(50),
        EditBuffer::delete_forward,
    )
    .unwrap();
    assert_eq!(text_of(&buffer), "*(x+1");
    // 6. select range & replace with insert_char (atomic selection replacement)
    buffer.extend_right();
    buffer.extend_right();
    stack.close_group();
    assert_eq!(
        buffer
            .selection()
            .map(|s| (s.anchor().index, s.active().index)),
        Some((0, 2))
    );
    record_edit(&mut buffer, &mut stack, EditKind::InsertChar, ms(60), |b| {
        b.insert_char('9')
    })
    .unwrap();
    assert_eq!(text_of(&buffer), "9x+1");
    // 7. clear
    record_edit(
        &mut buffer,
        &mut stack,
        EditKind::Atomic,
        ms(70),
        EditBuffer::clear,
    )
    .unwrap();
    assert_eq!(text_of(&buffer), "");
    assert_eq!(stack.undo_len(), 7);

    // Undo all 7 steps back to empty, checking selection & auto-bracketing restore.
    let expected_after_undo = [
        ("9x+1", 1, None),
        ("*(x+1", 2, Some(0)),
        ("2*(x+1", 0, None),
        ("2*(x+1)", 7, None),
        ("2*", 2, None),
        ("2", 1, None),
        ("", 0, None),
    ];
    for (exp_text, exp_cursor, exp_anchor) in expected_after_undo {
        assert_eq!(
            stack.undo(|s| buffer.restore(s).map(|_| ())),
            Ok(UndoOutcome::Applied)
        );
        assert_eq!(text_of(&buffer), exp_text);
        assert_eq!(buffer.cursor().index, exp_cursor);
        assert_eq!(buffer.selection().map(|s| s.anchor().index), exp_anchor);
    }
    assert_eq!(
        stack.undo(|s| buffer.restore(s).map(|_| ())),
        Ok(UndoOutcome::Empty)
    );

    // Redo all 7 steps forward.
    let expected_after_redo = ["2", "2*", "2*(x+1)", "2*(x+1", "*(x+1", "9x+1", ""];
    for exp_text in expected_after_redo {
        assert_eq!(
            stack.redo(|s| buffer.restore(s).map(|_| ())),
            Ok(UndoOutcome::Applied)
        );
        assert_eq!(text_of(&buffer), exp_text);
    }
    assert_eq!(
        stack.redo(|s| buffer.restore(s).map(|_| ())),
        Ok(UndoOutcome::Empty)
    );
}

#[test]
fn no_ops_and_rejected_edits_leave_undo_and_redo_stacks_unchanged() {
    let mut buffer = EditBuffer::new();
    let mut stack: UndoStack<EditState> = UndoStack::new();

    // No-ops on empty line.
    record_edit(
        &mut buffer,
        &mut stack,
        EditKind::DeleteBackward,
        ms(1),
        EditBuffer::delete_backward,
    )
    .unwrap();
    record_edit(
        &mut buffer,
        &mut stack,
        EditKind::DeleteForward,
        ms(2),
        EditBuffer::delete_forward,
    )
    .unwrap();
    record_edit(
        &mut buffer,
        &mut stack,
        EditKind::Atomic,
        ms(3),
        EditBuffer::clear,
    )
    .unwrap();
    assert_eq!(
        (stack.undo_len(), stack.redo_len(), buffer.version().get()),
        (0, 0, 0)
    );

    // Push two groups and undo one so redo tail is non-empty.
    record_edit(&mut buffer, &mut stack, EditKind::Atomic, ms(10), |b| {
        b.insert_text("1+2")
    })
    .unwrap();
    record_edit(&mut buffer, &mut stack, EditKind::Atomic, ms(20), |b| {
        b.insert_text("+3")
    })
    .unwrap();
    stack.undo(|s| buffer.restore(s).map(|_| ())).unwrap();
    assert_eq!((stack.undo_len(), stack.redo_len()), (1, 1));
    let snapshot_before = (buffer.clone(), stack.clone());

    // No-op delete_forward at end of line must not truncate redo.
    buffer.move_to_end();
    record_edit(
        &mut buffer,
        &mut stack,
        EditKind::DeleteForward,
        ms(30),
        EditBuffer::delete_forward,
    )
    .unwrap();
    assert_eq!((buffer.clone(), stack.clone()), snapshot_before);

    // Rejected edits: Character, InsertTooLong, TooManyItems, TooDeep, NotInSnapshot.
    assert_eq!(
        record_edit(&mut buffer, &mut stack, EditKind::InsertChar, ms(31), |b| {
            b.insert_char(',')
        }),
        Err(Rejected::Character(','))
    );
    let over_insert = "1".repeat(MAX_INSERT_BYTES + 1);
    assert_eq!(
        record_edit(&mut buffer, &mut stack, EditKind::Atomic, ms(32), |b| {
            b.insert_text(&over_insert)
        }),
        Err(Rejected::InsertTooLong)
    );
    let deep = "(".repeat(MAX_PARSE_DEPTH + 1);
    assert_eq!(
        record_edit(&mut buffer, &mut stack, EditKind::Atomic, ms(33), |b| {
            b.insert_text(&deep)
        }),
        Err(Rejected::TooDeep)
    );
    let snap = buffer.snapshot();
    let bad_frag = Fragment::new(snap.root(), 0..snap.items().len() + 2).unwrap();
    assert_eq!(
        record_edit(&mut buffer, &mut stack, EditKind::Atomic, ms(34), |b| {
            b.insert_fragment(&snap, bad_frag)
        }),
        Err(Rejected::NotInSnapshot)
    );
    assert_eq!((buffer.clone(), stack.clone()), snapshot_before);

    // TooManyItems rejection preserves buffer and redo tail.
    let mut full = EditBuffer::new();
    let mut full_stack: UndoStack<EditState> = UndoStack::new();
    let max_text = "1".repeat(MAX_ITEMS);
    record_edit(&mut full, &mut full_stack, EditKind::Atomic, ms(1), |b| {
        b.insert_text(&max_text)
    })
    .unwrap();
    let full_before = (full.clone(), full_stack.clone());
    assert_eq!(
        record_edit(
            &mut full,
            &mut full_stack,
            EditKind::InsertChar,
            ms(2),
            |b| b.insert_char('2')
        ),
        Err(Rejected::TooManyItems)
    );
    assert_eq!((full, full_stack), full_before);
}

#[test]
fn cursor_and_selection_moves_break_grouping_without_pushing_entries() {
    let moves: [fn(&mut EditBuffer); 7] = [
        EditBuffer::move_left,
        EditBuffer::move_right,
        EditBuffer::move_to_start,
        EditBuffer::move_to_end,
        EditBuffer::extend_left,
        EditBuffer::extend_right,
        EditBuffer::select_all,
    ];

    for mv in moves {
        let mut buffer = EditBuffer::new();
        let mut stack: UndoStack<EditState> = UndoStack::new();
        record_edit(&mut buffer, &mut stack, EditKind::InsertChar, ms(10), |b| {
            b.insert_char('a')
        })
        .unwrap();
        record_edit(&mut buffer, &mut stack, EditKind::InsertChar, ms(20), |b| {
            b.insert_char('b')
        })
        .unwrap();
        assert_eq!(stack.undo_len(), 1);
        let v_before_move = buffer.version();

        mv(&mut buffer);
        stack.close_group();
        assert_eq!(buffer.version(), v_before_move);
        assert_eq!(stack.undo_len(), 1);

        // Next character within 500 ms still opens a second group because the move closed the first.
        record_edit(&mut buffer, &mut stack, EditKind::InsertChar, ms(30), |b| {
            b.insert_char('c')
        })
        .unwrap();
        assert_eq!(stack.undo_len(), 2);
    }
}

#[test]
fn fake_clock_time_window_groups_within_500ms_and_splits_above_500ms() {
    let mut buffer = EditBuffer::new();
    let mut stack: UndoStack<EditState> = UndoStack::new();
    assert_eq!(stack.group_window_ns(), UNDO_GROUP_WINDOW_NS);

    // Three characters within 500 ms inter-edit intervals merge into one group.
    record_edit(
        &mut buffer,
        &mut stack,
        EditKind::InsertChar,
        ms(100),
        |b| b.insert_char('1'),
    )
    .unwrap();
    record_edit(
        &mut buffer,
        &mut stack,
        EditKind::InsertChar,
        ms(350),
        |b| b.insert_char('2'),
    )
    .unwrap();
    record_edit(
        &mut buffer,
        &mut stack,
        EditKind::InsertChar,
        ms(850),
        |b| b.insert_char('3'),
    )
    .unwrap();
    assert_eq!(text_of(&buffer), "123");
    assert_eq!(stack.undo_len(), 1);

    // Strictly greater than 500 ms (500 ms + 1 ns) opens a second group.
    record_edit(
        &mut buffer,
        &mut stack,
        EditKind::InsertChar,
        MonoTime::from_nanos(850_000_000 + UNDO_GROUP_WINDOW_NS + 1),
        |b| b.insert_char('4'),
    )
    .unwrap();
    assert_eq!(text_of(&buffer), "1234");
    assert_eq!(stack.undo_len(), 2);

    // One undo removes '4', second undo removes the entire merged '123' group.
    stack.undo(|s| buffer.restore(s).map(|_| ())).unwrap();
    assert_eq!(text_of(&buffer), "123");
    assert_eq!(buffer.cursor().index, 3);
    stack.undo(|s| buffer.restore(s).map(|_| ())).unwrap();
    assert_eq!(text_of(&buffer), "");
    assert_eq!(buffer.cursor().index, 0);
}

#[test]
fn default_depth_cap_keeps_100_groups_and_evicts_oldest_on_101st() {
    // Exactly at DEFAULT_UNDO_DEPTH (100).
    let mut at_limit = EditBuffer::new();
    let mut stack_at: UndoStack<EditState> = UndoStack::new();
    for i in 0..DEFAULT_UNDO_DEPTH {
        let ch = if i % 2 == 0 { '1' } else { '2' };
        let t = MonoTime::from_nanos((i as u64 + 1) * 1_000_000_000);
        record_edit(&mut at_limit, &mut stack_at, EditKind::InsertChar, t, |b| {
            b.insert_char(ch)
        })
        .unwrap();
    }
    assert_eq!(stack_at.undo_len(), DEFAULT_UNDO_DEPTH);
    for _ in 0..DEFAULT_UNDO_DEPTH {
        assert_eq!(
            stack_at.undo(|s| at_limit.restore(s).map(|_| ())),
            Ok(UndoOutcome::Applied)
        );
    }
    assert_eq!(text_of(&at_limit), "");
    assert_eq!(
        stack_at.undo(|s| at_limit.restore(s).map(|_| ())),
        Ok(UndoOutcome::Empty)
    );

    // One over DEFAULT_UNDO_DEPTH (101) evicts the oldest entry ("" -> "1").
    let mut over_limit = EditBuffer::new();
    let mut stack_over: UndoStack<EditState> = UndoStack::new();
    for i in 0..=DEFAULT_UNDO_DEPTH {
        let ch = if i % 2 == 0 { '1' } else { '2' };
        let t = MonoTime::from_nanos((i as u64 + 1) * 1_000_000_000);
        record_edit(
            &mut over_limit,
            &mut stack_over,
            EditKind::InsertChar,
            t,
            |b| b.insert_char(ch),
        )
        .unwrap();
    }
    assert_eq!(stack_over.undo_len(), DEFAULT_UNDO_DEPTH);
    for _ in 0..DEFAULT_UNDO_DEPTH {
        assert_eq!(
            stack_over.undo(|s| over_limit.restore(s).map(|_| ())),
            Ok(UndoOutcome::Applied)
        );
    }
    // Stops at the before-state of entry #2 ("1"), because entry #1 was evicted.
    assert_eq!(text_of(&over_limit), "1");
    assert_eq!(
        stack_over.undo(|s| over_limit.restore(s).map(|_| ())),
        Ok(UndoOutcome::Empty)
    );
}

#[test]
fn out_and_context_expose_the_round_injected_clock() {
    #[derive(Default)]
    struct DummyPort;
    impl JobPort for DummyPort {
        type Request = ();
        type Submission = ();
        type Rejection = ();
        type CancelAnswer = ();
        type Report = ();
        fn submit(&mut self, _: ()) -> Result<(), ()> {
            Ok(())
        }
        fn cancel(&mut self, _: &()) {}
        fn take_reports(&mut self, _: &mut Vec<()>) -> usize {
            0
        }
    }

    #[derive(Clone, Debug, PartialEq)]
    struct ProbeControl;
    impl Control<ClockApp> for ProbeControl {
        type State = ();
        fn kind(&self) -> Kind {
            Kind::new("probe")
        }
        fn handle(
            &self,
            phase: Phase,
            _: &kosmo_ui::Command,
            cx: &mut Context<'_, ClockApp, ()>,
        ) -> Handling {
            if phase == Phase::Target {
                cx.message(cx.time());
                Handling::Handled
            } else {
                Handling::Unhandled
            }
        }
        fn draw(&self, _: &mut DrawContext<'_, ()>) {}
    }

    #[derive(Default)]
    struct ClockApp {
        seen: Vec<(MonoTime, MonoTime)>,
    }
    impl App for ClockApp {
        type Message = MonoTime;
        type Control = ProbeControl;
        type Port = DummyPort;
        fn update(&mut self, message: Message<Self>, out: &mut Out<Self>) {
            if let Message::Own(from_control) = message {
                self.seen.push((from_control, out.time()));
            }
        }
        fn view(&self) -> View<ProbeControl> {
            View::new(Key::new(0), ProbeControl).region().focused()
        }
    }

    let surface = SurfaceId::new(1);
    let stamp = Stamp::new(Epoch::new(1), FocusGen::new(1));
    let round_time = MonoTime::from_nanos(123_456_789);
    let mut runtime = Runtime::new();
    let mut app = ClockApp::default();

    // Round 1: build the view tree and focus the surface.
    let mut first = Input::new(MonoTime::from_nanos(1));
    first.events.push(Event::FocusIn { surface, stamp });
    let _ = runtime.round(&mut app, first).finish(&app);

    // Round 2: dispatch a key at `round_time` so both `Context::time()` and `Out::time()` read it.
    let mut input = Input::new(round_time);
    input.events.push(Event::Key {
        surface,
        stamp,
        event: KeyEvent {
            usage: HidUsage::new(0x07, 0x04),
            meaning: KeyMeaning::Char('a'),
            mods: ModSet::EMPTY,
            action: KeyAction::Press,
            time: MonoTime::from_nanos(999),
            synthetic: false,
        },
    });
    let _ = runtime.round(&mut app, input).finish(&app);
    assert_eq!(app.seen, vec![(round_time, round_time)]);
}
