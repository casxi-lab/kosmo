//! Long generated input sequences: every rejection leaves the tree as it
//! was, the rules of the tree hold after every step, and the same inputs
//! give the same outcomes and the same scene.
//!
//! The inputs come from a fixed pseudo-random generator, so every run of
//! the tests steps through the same sequences. Small outputs, few keys and
//! small limits make collisions, full quotas and overlapping rectangles
//! common.

mod support;

use std::collections::BTreeSet;

use kosmo_scene::{
    Input, Layer, Limits, Outcome, OutputKey, Point, Rect, Rejection, SessionKey, Size, ViewKey,
    ViewKind, ViewTree,
};
use support::Checked;

/// The outputs of the generated trees.
const OUTPUTS: [Size; 2] = [Size::new(16, 12), Size::new(10, 8)];
/// The limits of the generated trees: more views can be asked for than the
/// tree takes, and more than a session takes.
const LIMITS: Limits = Limits {
    views: 8,
    views_per_session: 3,
};
/// The sessions that inputs name.
const SESSIONS: u64 = 4;
/// The steps of each sequence.
const STEPS: usize = 300;
/// The seeds of the sequences.
const SEEDS: std::ops::Range<u64> = 1..33;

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

    /// Whether an event of `percent` in 100 happens.
    fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }

    fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.below(items.len() as u64) as usize]
    }

    /// A view key below two more than `next_key`, mostly one of the last
    /// few, which are often still registered.
    fn view(&mut self, next_key: u64) -> ViewKey {
        if self.chance(75) {
            ViewKey::new(next_key.saturating_sub(self.below(6)))
        } else {
            ViewKey::new(self.below(next_key + 2))
        }
    }

    /// An output key, mostly of one of the two outputs and sometimes of
    /// an unknown one.
    fn output(&mut self) -> OutputKey {
        match self.below(20) {
            0..=8 => OutputKey::new(0),
            9..=16 => OutputKey::new(1),
            _ => OutputKey::new(2),
        }
    }

    /// A rectangle for `output`: mostly one inside it, sometimes one that
    /// is empty or reaches beyond its edges.
    fn rect(&mut self, output: OutputKey) -> Rect {
        let size = usize::try_from(output.get())
            .ok()
            .and_then(|position| OUTPUTS.get(position));
        match size {
            Some(size) if self.chance(70) => {
                let (width, height) = (u64::from(size.width), u64::from(size.height));
                let (x, y) = (self.below(width), self.below(height));
                let (w, h) = (1 + self.below(width - x), 1 + self.below(height - y));
                Rect::new(x as u32, y as u32, w as u32, h as u32)
            }
            _ => Rect::new(
                self.below(18) as u32,
                self.below(14) as u32,
                self.below(12) as u32,
                self.below(10) as u32,
            ),
        }
    }
}

/// The next input for `tree`: mostly ones that keep to the rules, often
/// ones that break one of them. `next_key` is one more than the greatest
/// view key generated so far.
fn input(numbers: &mut Numbers, tree: &ViewTree, next_key: &mut u64) -> Input {
    match numbers.below(20) {
        0..=5 => {
            let view = if numbers.chance(80) {
                *next_key += 1;
                ViewKey::new(*next_key)
            } else {
                numbers.view(*next_key)
            };
            let kind = numbers.pick(&[ViewKind::Application, ViewKind::Shell]);
            Input::Register {
                view,
                session: SessionKey::new(numbers.below(SESSIONS)),
                kind,
            }
        }
        6..=12 => {
            let view = numbers.view(*next_key);
            let layer = match tree.view(view) {
                Some(known) if numbers.chance(75) => known.kind.layer(),
                _ => numbers.pick(&Layer::ALL),
            };
            let output = numbers.output();
            Input::Place {
                view,
                output,
                layer,
                rect: numbers.rect(output),
            }
        }
        13..=16 => {
            let output = numbers.output();
            let layer = if numbers.chance(80) {
                numbers.pick(&[Layer::Application, Layer::Shell])
            } else {
                numbers.pick(&Layer::ALL)
            };
            let mut order: Vec<ViewKey> = tree
                .stacking_order(output, layer)
                .unwrap_or_default()
                .to_vec();
            for at in (1..order.len()).rev() {
                let other = numbers.below(at as u64 + 1) as usize;
                order.swap(at, other);
            }
            match numbers.below(8) {
                0 => {
                    order.pop();
                }
                1 => order.push(numbers.view(*next_key)),
                2 if !order.is_empty() => order.push(order[0]),
                _ => {}
            }
            Input::StackingOrder {
                output,
                layer,
                order,
            }
        }
        17 => Input::Destroy {
            view: numbers.view(*next_key),
        },
        _ => Input::CloseSession {
            session: SessionKey::new(numbers.below(SESSIONS + 1)),
        },
    }
}

/// The outcomes of the sequence of `seed` on a new tree, and the tree after
/// it; `each` sees the tree before and after each step with its input and
/// outcome.
fn run(
    seed: u64,
    mut each: impl FnMut(&ViewTree, &Input, Outcome, &ViewTree),
) -> Checked<(Vec<Outcome>, ViewTree)> {
    let mut tree = support::tree(&OUTPUTS, LIMITS)?;
    let mut numbers = Numbers::new(seed);
    let mut next_key = 0;
    let mut outcomes = Vec::new();
    for _ in 0..STEPS {
        let input = input(&mut numbers, &tree, &mut next_key);
        let before = tree.clone();
        let outcome = tree.step(input.clone());
        each(&before, &input, outcome, &tree);
        outcomes.push(outcome);
    }
    Ok((outcomes, tree))
}

/// The points at which the rules are checked: the corners of each
/// rectangle of `scene` and the pixels just outside them, and the corners
/// of the output of `size` and the pixels just outside it.
fn probes(scene: &[kosmo_scene::Placed], size: Size) -> Vec<Point> {
    let mut edges = vec![(0, 0, u64::from(size.width), u64::from(size.height))];
    edges.extend(scene.iter().map(|placed| {
        let rect = placed.rect;
        (rect.x, rect.y, rect.right(), rect.bottom())
    }));
    let mut points = BTreeSet::new();
    for (left, top, right, bottom) in edges {
        let last = |edge: u64| {
            edge.checked_sub(1)
                .and_then(|edge| u32::try_from(edge).ok())
        };
        let xs = [
            left.checked_sub(1),
            Some(left),
            last(right),
            u32::try_from(right).ok(),
        ];
        let ys = [
            top.checked_sub(1),
            Some(top),
            last(bottom),
            u32::try_from(bottom).ok(),
        ];
        for x in xs.into_iter().flatten() {
            for y in ys.into_iter().flatten() {
                points.insert((x, y));
            }
        }
    }
    points.into_iter().map(|(x, y)| Point::new(x, y)).collect()
}

/// The rules of the tree that the queries can read: every placed view is
/// in the scene of its output once, in the layer of its kind, with a
/// rectangle that is not empty and lies inside the output; the layers of a
/// scene only grow from the bottom; the stacking order of each layer of an
/// output holds exactly the views of that layer in the scene, in the same
/// order; the background, overlay and trusted layers are empty; the limits
/// hold; and hit tests and occlusion agree with the scene.
fn check_rules(tree: &ViewTree) -> Checked {
    if tree.view_count() > LIMITS.views {
        return Err(format!("{} views", tree.view_count()));
    }
    for session in 0..=SESSIONS {
        let count = tree.session_view_count(SessionKey::new(session));
        if count > LIMITS.views_per_session {
            return Err(format!("session {session} has {count} views"));
        }
    }
    let mut seen = BTreeSet::new();
    for (position, size) in OUTPUTS.iter().enumerate() {
        let output = OutputKey::new(position as u64);
        let scene: Vec<_> = tree.scene(output).collect();
        for layer in [Layer::Background, Layer::Overlay, Layer::Trusted] {
            if tree.stacking_order(output, layer) != Some(&[][..]) {
                return Err(format!("{layer:?} of {output:?} holds a view"));
            }
        }
        for layer in Layer::ALL {
            let in_scene: Vec<ViewKey> = scene
                .iter()
                .filter(|placed| placed.layer == layer)
                .map(|placed| placed.view)
                .collect();
            let order = tree.stacking_order(output, layer);
            if order != Some(&in_scene[..]) {
                return Err(format!(
                    "the order of {layer:?} of {output:?} is {order:?}, its scene {in_scene:?}"
                ));
            }
        }
        if !scene.is_sorted_by_key(|placed| placed.layer) {
            return Err(format!(
                "the layers of {output:?} are out of order: {scene:?}"
            ));
        }
        for placed in &scene {
            let view = tree.view(placed.view).ok_or("a placed view is unknown")?;
            let placement = view.placement.ok_or("a view in the scene is not placed")?;
            if placement.output != output
                || placement.layer != placed.layer
                || placement.rect != placed.rect
                || placed.layer != view.kind.layer()
                || placed.rect.is_empty()
                || !placed.rect.lies_inside(*size)
                || !seen.insert(placed.view)
            {
                return Err(format!("{placed:?} breaks a rule: {view:?}"));
            }
        }
        for point in probes(&scene, *size) {
            let top = scene
                .iter()
                .rev()
                .find(|placed| placed.rect.contains(point));
            if tree.hit_test(output, point) != top.map(|placed| placed.view) {
                return Err(format!("the hit test at {point:?} of {output:?}"));
            }
            for (below, placed) in scene.iter().enumerate() {
                let covered = scene[below + 1..]
                    .iter()
                    .any(|above| above.rect.contains(point));
                if tree.is_occluded(placed.view, point) != Some(covered) {
                    return Err(format!("the occlusion of {placed:?} at {point:?}"));
                }
            }
        }
    }
    // Every view key generated is at most one more than the number of steps.
    let placed = (0..=STEPS as u64 + 1)
        .filter_map(|key| tree.view(ViewKey::new(key)))
        .filter(|view| view.placement.is_some())
        .count();
    if placed != seen.len() {
        return Err(format!("{placed} placed views, {} in scenes", seen.len()));
    }
    Ok(())
}

#[test]
fn every_rejection_of_a_generated_sequence_leaves_the_tree_as_it_was() -> Checked {
    let mut reasons = BTreeSet::new();
    let mut accepted = 0;
    for seed in SEEDS {
        run(seed, |before, input, outcome, after| match outcome {
            Outcome::Accepted => accepted += 1,
            Outcome::Rejected(reason) => {
                reasons.insert(reason);
                assert_eq!(after, before, "seed {seed}: {input:?} gave {reason:?}");
            }
        })?;
    }
    // The sequences reach every reason, and are mostly accepted.
    assert_eq!(
        reasons,
        BTreeSet::from([
            Rejection::ViewKeyNotGreater,
            Rejection::SessionQuotaFull,
            Rejection::TreeFull,
            Rejection::UnknownView,
            Rejection::UnknownOutput,
            Rejection::LayerNotAllowed,
            Rejection::EmptyRect,
            Rejection::OutsideOutput,
            Rejection::NotAPermutation,
        ])
    );
    assert!(accepted > STEPS * SEEDS.count() / 3, "{accepted} accepted");
    Ok(())
}

#[test]
fn the_rules_of_the_tree_hold_after_every_step_of_a_generated_sequence() -> Checked {
    let mut most = 0;
    for seed in SEEDS {
        run(seed, |_, input, outcome, after| {
            if let Err(broken) = check_rules(after) {
                panic!("seed {seed}: after {input:?} gave {outcome:?}: {broken}");
            }
            most = most.max(after.scene(OutputKey::new(0)).count());
        })?;
    }
    // The scenes grow beyond a view or two.
    assert!(most >= 4, "at most {most} views in a scene");
    Ok(())
}

#[test]
fn the_same_inputs_give_the_same_outcomes_and_the_same_scene() -> Checked {
    for seed in SEEDS {
        let (outcomes, tree) = run(seed, |_, _, _, _| {})?;
        let (again, other) = run(seed, |_, _, _, _| {})?;
        assert_eq!(outcomes, again, "seed {seed}");
        assert_eq!(tree, other, "seed {seed}");
        for position in 0..3 {
            let output = OutputKey::new(position);
            assert!(tree.scene(output).eq(other.scene(output)), "seed {seed}");
        }
    }
    Ok(())
}
