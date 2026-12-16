//! Long generated input sequences: every rejected input and dropped key
//! event leaves the core as it was, the rules of focus hold after every
//! step, and the same inputs give the same outcomes and the same core.
//!
//! The inputs come from a fixed pseudo-random generator, so every run of
//! the tests steps through the same sequences. Few sessions, views and
//! keys and small limits make full limits, stale generations and repeated
//! keys common.

mod support;

use kosmo_focus::{Focus, Input, Limits, MAX_POPUP_DEPTH, Outcome, Output, SessionKey, ViewKey};
use kosmo_types::{FocusGen, HidUsage, InputRecord, KeyAction, KeyState, MonoTime, RecordBody};
use support::{Checked, EPOCH, K0, K1, K2, RESERVED, STOP, SYSTEM, build, event};

/// The limits of the generated cores: more sessions, views and pressed
/// keys can be asked for than the core takes.
const LIMITS: Limits = Limits {
    sessions: 3,
    views: 4,
    pressed_keys: 2,
};
/// The usages that key events and records name: three ordinary keys and
/// the two reserved keys.
const USAGES: [HidUsage; 5] = [K0, K1, K2, STOP, SYSTEM];
/// The generations that the generated cores start at.
const STARTS: [u64; 2] = [0, u64::MAX - 3];
/// The steps of each sequence.
const STEPS: usize = 400;
/// The seeds of the sequences, for each start.
const SEEDS: std::ops::Range<u64> = 1..17;

/// A xorshift generator: the same seed gives the same numbers.
struct Numbers(u64);

impl Numbers {
    fn new(seed: u64) -> Numbers {
        Numbers(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// A number below `bound`, which is not 0.
    fn below(&mut self, bound: u64) -> u64 {
        self.next() % bound
    }

    fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.below(items.len() as u64) as usize]
    }

    /// A key at or below one more than `next`, mostly one of the last few.
    fn key(&mut self, next: u64) -> u64 {
        next.saturating_sub(self.below(5)) + u64::from(self.below(8) == 0)
    }
}

/// The next input for `focus`. `next_session` and `next_view` are the
/// greatest session and view keys generated for a registration so far.
fn input(
    numbers: &mut Numbers,
    focus: &Focus,
    next_session: &mut u64,
    next_view: &mut u64,
) -> Input {
    let actions = [
        KeyAction::Press,
        KeyAction::Release,
        KeyAction::Repeat,
        KeyAction::LongPress,
    ];
    match numbers.below(28) {
        0..=1 => {
            *next_session += 1;
            Input::RegisterSession {
                session: SessionKey::new(numbers.key(*next_session)),
            }
        }
        2..=3 => {
            *next_view += 1;
            Input::RegisterView {
                view: ViewKey::new(numbers.key(*next_view)),
                session: SessionKey::new(numbers.key(*next_session)),
            }
        }
        4..=5 => {
            *next_view += 1;
            let live_views: Vec<(ViewKey, SessionKey)> = focus.views().collect();
            let (session, parent) = if !live_views.is_empty() && numbers.below(4) != 0 {
                let (p, s) = numbers.pick(&live_views);
                let sess = if numbers.below(5) == 0 {
                    SessionKey::new(numbers.key(*next_session))
                } else {
                    s
                };
                (sess, p)
            } else {
                (
                    SessionKey::new(numbers.key(*next_session)),
                    ViewKey::new(numbers.key(*next_view)),
                )
            };
            Input::RegisterPopupView {
                view: ViewKey::new(numbers.key(*next_view)),
                session,
                parent,
            }
        }
        6 => Input::DestroyView {
            view: ViewKey::new(numbers.key(*next_view)),
        },
        7 => Input::CloseSession {
            session: SessionKey::new(numbers.key(*next_session)),
        },
        8..=10 => Input::FocusDecision {
            view: (numbers.below(5) != 0).then(|| ViewKey::new(numbers.key(*next_view))),
        },
        11 => Input::ForegroundDecision {
            session: (numbers.below(4) != 0).then(|| SessionKey::new(numbers.key(*next_session))),
        },
        12..=13 => {
            let current = focus.generation().get();
            let generation = match numbers.below(3) {
                0 => current.wrapping_sub(1),
                1 => current.wrapping_add(1),
                _ => current,
            };
            Input::FocusRequest {
                session: focus
                    .holder_session()
                    .filter(|_| numbers.below(4) != 0)
                    .unwrap_or_else(|| SessionKey::new(numbers.key(*next_session))),
                view: ViewKey::new(numbers.key(*next_view)),
                generation: FocusGen::new(generation),
            }
        }
        14..=15 => {
            let current = focus.generation().get();
            let generation = match numbers.below(3) {
                0 => current.wrapping_sub(1),
                1 => current.wrapping_add(1),
                _ => current,
            };
            Input::ShellFocusTransfer {
                view: ViewKey::new(numbers.key(*next_view)),
                generation: FocusGen::new(generation),
            }
        }
        16..=22 => Input::Key(event(numbers.pick(&USAGES), numbers.pick(&actions))),
        _ => {
            let body = match numbers.below(10) {
                0 => RecordBody::PacketEnd,
                1 => RecordBody::Dropped,
                _ => RecordBody::Key {
                    usage: numbers.pick(&USAGES),
                    state: numbers.pick(&[KeyState::Press, KeyState::Release]),
                },
            };
            Input::Record(InputRecord {
                time: MonoTime::from_nanos(numbers.next()),
                body,
            })
        }
    }
}

/// Returns whether `candidate` equals `root` or descends from `root` in `focus`.
fn is_in_subtree(focus: &Focus, candidate: ViewKey, root: ViewKey) -> bool {
    let mut cur = candidate;
    for _ in 0..=MAX_POPUP_DEPTH {
        if cur == root {
            return true;
        }
        match focus.view_parent(cur) {
            Some(parent) => cur = parent,
            None => return false,
        }
    }
    false
}

/// Computes the nearest ancestor of `holder` in `before` outside the subtree of
/// `destroyed`, returning `None` if no ancestor survives.
fn expected_surviving_ancestor(
    before: &Focus,
    holder: ViewKey,
    destroyed: ViewKey,
) -> Option<ViewKey> {
    let mut cur = holder;
    for _ in 0..=MAX_POPUP_DEPTH {
        let parent = before.view_parent(cur)?;
        if !is_in_subtree(before, parent, destroyed) && before.view_session(parent).is_some() {
            return Some(parent);
        }
        cur = parent;
    }
    None
}

/// Checks the rules of one step: `before` stepped with `input` gave
/// `outcome` and became `after`.
fn check_step(before: &Focus, input: &Input, outcome: &Outcome, after: &Focus) {
    let shown = format!("{input:?} gave {outcome:?}");
    match outcome {
        Outcome::Rejected(_) | Outcome::Dropped(_) => assert_eq!(after, before, "{shown}"),
        Outcome::Accepted(outputs) => {
            let bound = LIMITS.pressed_keys + 2;
            assert!(outputs.len() <= bound, "{shown}");
            let changed = after.holder() != before.holder();
            let next = before.generation().get().checked_add(1);
            if changed {
                assert_eq!(Some(after.generation().get()), next, "{shown}");
                assert!(
                    matches!(
                        input,
                        Input::FocusDecision { .. }
                            | Input::FocusRequest { .. }
                            | Input::ShellFocusTransfer { .. }
                            | Input::DestroyView { .. }
                            | Input::CloseSession { .. }
                    ),
                    "{shown}"
                );
            } else {
                assert_eq!(after.generation(), before.generation(), "{shown}");
            }
            match input {
                Input::DestroyView { view } => {
                    if let Some(holder) = before.holder()
                        && is_in_subtree(before, holder, *view)
                    {
                        let expected_holder = if next == Some(u64::MAX) {
                            None
                        } else {
                            expected_surviving_ancestor(before, holder, *view)
                        };
                        assert_eq!(after.holder(), expected_holder, "{shown}");
                    } else {
                        assert_eq!(after.holder(), before.holder(), "{shown}");
                    }
                }
                Input::CloseSession { session } => {
                    if before.holder_session() == Some(*session) {
                        assert_eq!(after.holder(), None, "{shown}");
                    } else {
                        assert_eq!(after.holder(), before.holder(), "{shown}");
                    }
                }
                Input::ShellFocusTransfer { view, .. } => {
                    assert_eq!(after.holder(), Some(*view), "{shown}");
                }
                Input::Record(_) => {
                    assert_eq!(after, before, "{shown}");
                }
                _ => {}
            }
            for output in outputs {
                if let Output::Key { view, stamp, .. } = output {
                    assert_eq!(Some(*view), after.holder(), "{shown}");
                    assert_eq!(*stamp, after.stamp(), "{shown}");
                }
            }
        }
    }
    // The state is consistent after every step.
    if after.holder().is_none() {
        assert_eq!(after.pressed_keys().count(), 0, "{shown}");
    }
    if after.generation() == FocusGen::new(u64::MAX) {
        assert_eq!(after.holder(), None, "{shown}");
    }
    if let Some(view) = after.holder() {
        assert!(after.view_session(view).is_some(), "{shown}");
    }
    if let Some(session) = after.foreground() {
        assert!(after.is_open(session), "{shown}");
    }
    assert!(
        after.views().all(|(view, session)| {
            if !after.is_open(session) {
                return false;
            }
            let mut cur = view;
            let mut depth = 0;
            while let Some(parent) = after.view_parent(cur) {
                depth += 1;
                if depth > MAX_POPUP_DEPTH
                    || parent >= cur
                    || after.view_session(parent) != Some(session)
                {
                    return false;
                }
                cur = parent;
            }
            true
        }),
        "{shown}"
    );
    assert!(after.sessions().count() <= LIMITS.sessions, "{shown}");
    assert!(after.views().count() <= LIMITS.views, "{shown}");
    assert!(
        after.pressed_keys().count() <= LIMITS.pressed_keys,
        "{shown}"
    );
    assert!(
        after
            .pressed_keys()
            .all(|usage| after.reserved(usage).is_none()),
        "{shown}"
    );
    assert_eq!(
        after.reserved_keys().collect::<Vec<_>>(),
        RESERVED,
        "{shown}"
    );
    assert_eq!(after.epoch(), EPOCH, "{shown}");
}

/// The inputs and outcomes of the sequence of `seed` on a new core at
/// generation `start`, and the core after it, checking every step.
fn run(start: u64, seed: u64) -> Checked<(Vec<(Input, Outcome)>, Focus)> {
    let mut focus = build(EPOCH, start, &RESERVED, LIMITS)?;
    let mut numbers = Numbers::new(seed);
    let (mut next_session, mut next_view) = (0, 0);
    let mut steps = Vec::new();
    for _ in 0..STEPS {
        let input = input(&mut numbers, &focus, &mut next_session, &mut next_view);
        let before = focus.clone();
        let outcome = focus.step(input);
        check_step(&before, &input, &outcome, &focus);
        steps.push((input, outcome));
    }
    Ok((steps, focus))
}

#[test]
fn generated_sequences_keep_the_rules_of_focus_at_every_step() -> Checked {
    let mut kinds = [0_usize; 3];
    let mut accepted_popup_registrations = 0_usize;
    let mut accepted_shell_transfers = 0_usize;
    let mut popup_ancestor_restorations = 0_usize;
    for start in STARTS {
        for seed in SEEDS {
            let (steps, _) = run(start, seed)?;
            let mut replay = build(EPOCH, start, &RESERVED, LIMITS)?;
            for (input, outcome) in steps {
                let before = replay.clone();
                let got = replay.step(input);
                assert_eq!(got, outcome);
                match (&input, &outcome) {
                    (Input::RegisterPopupView { .. }, Outcome::Accepted(_)) => {
                        accepted_popup_registrations += 1;
                    }
                    (Input::ShellFocusTransfer { .. }, Outcome::Accepted(_)) => {
                        accepted_shell_transfers += 1;
                    }
                    (Input::DestroyView { .. }, Outcome::Accepted(_)) => {
                        if let Some(prev_holder) = before.holder()
                            && before.view_parent(prev_holder).is_some()
                            && replay.holder().is_some()
                            && replay.holder() != Some(prev_holder)
                        {
                            popup_ancestor_restorations += 1;
                        }
                    }
                    _ => {}
                }
                let kind = match outcome {
                    Outcome::Accepted(_) => 0,
                    Outcome::Dropped(_) => 1,
                    Outcome::Rejected(_) => 2,
                };
                kinds[kind] += 1;
            }
        }
    }
    // The sequences reach all three kinds of outcome often.
    assert!(kinds.iter().all(|count| *count > 100), "{kinds:?}");
    assert!(
        accepted_popup_registrations > 0,
        "sequences must exercise accepted RegisterPopupView"
    );
    assert!(
        accepted_shell_transfers > 0,
        "sequences must exercise accepted ShellFocusTransfer"
    );
    assert!(
        popup_ancestor_restorations > 0,
        "sequences must exercise popup-close ancestor focus restoration"
    );
    Ok(())
}

#[test]
fn the_same_input_sequence_gives_the_same_outcomes_and_core_twice() -> Checked {
    for start in STARTS {
        for seed in SEEDS {
            let (steps, focus) = run(start, seed)?;
            // Replay the recorded inputs on a fresh core.
            let mut again = build(EPOCH, start, &RESERVED, LIMITS)?;
            for (input, outcome) in &steps {
                assert_eq!(again.step(*input), *outcome, "{input:?}");
            }
            assert_eq!(again, focus);
            // And the generated sequence a second time.
            let (steps_again, focus_again) = run(start, seed)?;
            assert_eq!(steps_again, steps);
            assert_eq!(focus_again, focus);
        }
    }
    Ok(())
}
