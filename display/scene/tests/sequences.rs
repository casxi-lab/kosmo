//! Long generated input sequences: every rejection leaves the tree as it
//! was, all view-tree invariants hold after every step across every input
//! kind, and the same inputs give the same outcomes and the same scene.
//!
//! The inputs come from a fixed pseudo-random generator, so every run of
//! the tests steps through the same sequences. Small outputs, few keys and
//! small limits make collisions, full quotas, popup bounds, reserved areas,
//! dynamic outputs and overlapping rectangles common.

mod support;

use std::collections::BTreeSet;

use kosmo_scene::{
    Input, Layer, Limits, MAX_POPUP_DEPTH, Outcome, OutputConfig, OutputKey, Point, Rect,
    Rejection, SessionKey, Size, ViewKey, ViewKind, ViewTree,
};
use support::Checked;

/// The initial outputs of the generated trees.
const OUTPUTS: [OutputConfig; 2] = [
    OutputConfig::new(Size::new(16, 12), Some(Rect::new(0, 0, 16, 2))),
    OutputConfig::new(Size::new(10, 8), None),
];
/// The limits of the generated trees: more views can be asked for than the
/// tree takes, and more than a session takes.
const LIMITS: Limits = Limits {
    views: 8,
    views_per_session: 5,
};
/// Maximum simultaneous live outputs in generated trees.
const MAX_OUTPUTS: usize = 3;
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

    /// An output key, mostly one of the live outputs and sometimes an unknown
    /// one.
    fn output(&mut self, tree: &ViewTree, next_output: u64) -> OutputKey {
        let live: Vec<OutputKey> = tree.outputs().collect();
        if !live.is_empty() && self.chance(80) {
            self.pick(&live)
        } else {
            OutputKey::new(self.below(next_output + 2))
        }
    }

    /// A rectangle for `output`: mostly one inside it (often avoiding a top
    /// reserved strip), sometimes one that is empty or reaches beyond its edges.
    fn rect(&mut self, tree: &ViewTree, output: OutputKey) -> Rect {
        match tree.output_size(output) {
            Some(size) if self.chance(80) => {
                let (width, height) = (u64::from(size.width), u64::from(size.height));
                let min_y = match tree.reserved_area(output) {
                    Some(res) if res.y == 0 && res.bottom() < height && self.chance(65) => {
                        res.bottom()
                    }
                    _ => 0,
                };
                let x = self.below(width);
                let y = min_y + self.below(height - min_y);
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

/// Returns live placed views that currently have at least one placed descendant popup.
fn parents_with_placed_popups(tree: &ViewTree) -> Vec<ViewKey> {
    let mut parents = Vec::new();
    for output in tree.outputs() {
        if let Some(overlay) = tree.stacking_order(output, Layer::Overlay) {
            for &vk in overlay {
                if let Some(parent) = tree.parent(vk)
                    && !parents.contains(&parent)
                {
                    parents.push(parent);
                }
            }
        }
    }
    parents
}

/// Generates a rect inside `bounds`.
fn rect_inside(numbers: &mut Numbers, bounds: Rect) -> Rect {
    let bw = u64::from(bounds.width);
    let bh = u64::from(bounds.height);
    let dx = numbers.below(bw) as u32;
    let dy = numbers.below(bh) as u32;
    let rw = (1 + numbers.below(bw - u64::from(dx))) as u32;
    let rh = (1 + numbers.below(bh - u64::from(dy))) as u32;
    Rect::new(bounds.x + dx, bounds.y + dy, rw, rh)
}

/// Generates a submenu rect targeting valid edge-touching inside `root`,
/// touching `parent` while extending beyond `root`, or inside `root` while
/// detached from `parent`.
fn submenu_candidate(numbers: &mut Numbers, parent: Rect, root: Rect, out_size: Size) -> Rect {
    match numbers.below(4) {
        // Mode 0: valid submenu touching parent inside root (when space exists).
        0 => {
            if parent.right() < root.right() {
                let max_w = (root.right() - parent.right()) as u32;
                let w = (1 + numbers.below(u64::from(max_w))) as u32;
                Rect::new(
                    parent.right() as u32,
                    parent.y,
                    w,
                    parent.height.clamp(1, 2),
                )
            } else if parent.x > root.x {
                let max_w = parent.x - root.x;
                let w = (1 + numbers.below(u64::from(max_w))) as u32;
                Rect::new(parent.x - w, parent.y, w, parent.height.clamp(1, 2))
            } else if parent.bottom() < root.bottom() {
                let max_h = (root.bottom() - parent.bottom()) as u32;
                let h = (1 + numbers.below(u64::from(max_h))) as u32;
                Rect::new(
                    parent.x,
                    parent.bottom() as u32,
                    parent.width.clamp(1, 2),
                    h,
                )
            } else {
                rect_inside(numbers, parent)
            }
        }
        // Mode 1: touches parent AND fits output, but extends 1 px outside root
        // (exercises the root-bounds half of submenu validation).
        1 => {
            if root.right() < u64::from(out_size.width) {
                let x = (parent.right().saturating_sub(1)) as u32;
                let w = ((root.right() + 1).saturating_sub(u64::from(x))).max(1) as u32;
                Rect::new(x, parent.y, w, 1)
            } else if root.bottom() < u64::from(out_size.height) {
                let y = (parent.bottom().saturating_sub(1)) as u32;
                let h = ((root.bottom() + 1).saturating_sub(u64::from(y))).max(1) as u32;
                Rect::new(parent.x, y, 1, h)
            } else {
                Rect::new(parent.x, parent.y, 1, 1)
            }
        }
        // Mode 2: lies strictly inside root, but detached from parent by >= 1 px
        // (exercises the parent-touch half of submenu validation).
        2 => {
            let rx = (root.right() - 1) as u32;
            let by = (root.bottom() - 1) as u32;
            let corners = [
                Rect::new(root.x, root.y, 1, 1),
                Rect::new(rx, root.y, 1, 1),
                Rect::new(root.x, by, 1, 1),
                Rect::new(rx, by, 1, 1),
            ];
            corners
                .into_iter()
                .find(|cand| !cand.touches_or_intersects(parent))
                .unwrap_or_else(|| rect_inside(numbers, root))
        }
        _ => rect_inside(numbers, parent),
    }
}

/// The next input for `tree`: covers every Input variant, reaches every
/// Rejection variant, and exercises parent-move/hide popup cascades and
/// depth >= 2 submenu boundaries.
fn input(
    numbers: &mut Numbers,
    tree: &ViewTree,
    next_key: &mut u64,
    next_output: &mut u64,
) -> Input {
    match numbers.below(42) {
        0..=5 => {
            let view = if numbers.chance(80) {
                *next_key += 1;
                ViewKey::new(*next_key)
            } else {
                numbers.view(*next_key)
            };
            let kind = match numbers.below(10) {
                0..=4 => ViewKind::Application,
                5..=8 => ViewKind::Shell,
                _ => ViewKind::Popup, // triggers MissingParent
            };
            Input::Register {
                view,
                session: SessionKey::new(numbers.below(SESSIONS)),
                kind,
            }
        }
        6..=11 => {
            let view = if numbers.chance(85) {
                *next_key += 1;
                ViewKey::new(*next_key)
            } else {
                numbers.view(*next_key)
            };
            // Bias toward placed popups (for depth >= 2 chains & PopupDepthExceeded)
            // and placed roots so nested popups are frequently reachable.
            let deepest_popup = (1..=*next_key)
                .filter_map(|raw| {
                    let vk = ViewKey::new(raw);
                    let v = tree.view(vk)?;
                    (v.kind == ViewKind::Popup).then(|| {
                        let mut d = 0_usize;
                        let mut cur = vk;
                        while d <= MAX_POPUP_DEPTH
                            && let Some(p) = tree.parent(cur)
                        {
                            d += 1;
                            cur = p;
                        }
                        (d, usize::from(v.placement.is_some()), vk)
                    })
                })
                .max_by_key(|&(d, placed, _)| (d, placed))
                .map(|(_, _, vk)| vk);
            let mut placed_roots = Vec::new();
            for out in tree.outputs() {
                for layer in [
                    Layer::Background,
                    Layer::Application,
                    Layer::Shell,
                    Layer::Overlay,
                ] {
                    if let Some(order) = tree.stacking_order(out, layer) {
                        for &vk in order {
                            if tree.parent(vk).is_none() {
                                placed_roots.push(vk);
                            }
                        }
                    }
                }
            }
            let parent = match deepest_popup {
                Some(deep) if numbers.chance(60) => deep,
                _ if !placed_roots.is_empty() && numbers.chance(55) => numbers.pick(&placed_roots),
                _ => numbers.view(*next_key),
            };
            let session = match tree.view(parent) {
                Some(known) if numbers.chance(80) => known.session,
                _ => SessionKey::new(numbers.below(SESSIONS)),
            };
            Input::RegisterPopup {
                view,
                session,
                parent,
            }
        }
        12..=24 => {
            // Bias 1: move, shrink, or switch output on a parent that currently
            // has placed descendant popups to exercise Place cascade-unplace.
            let active_parents = parents_with_placed_popups(tree);
            if !active_parents.is_empty() && numbers.chance(25) {
                let parent = numbers.pick(&active_parents);
                if let Some(pv) = tree.view(parent)
                    && let Some(pl) = pv.placement
                {
                    let live: Vec<OutputKey> = tree.outputs().collect();
                    let (target_out, rect) = if live.len() > 1 && numbers.chance(35) {
                        let other = live
                            .iter()
                            .copied()
                            .find(|&o| o != pl.output)
                            .unwrap_or(pl.output);
                        let sz = tree.output_size(other).unwrap_or(Size::new(8, 6));
                        let safe_y = tree.reserved_area(other).map_or(0, |r| {
                            if r.y == 0 && r.bottom() < u64::from(sz.height) {
                                r.bottom() as u32
                            } else {
                                0
                            }
                        });
                        let h = sz.height.saturating_sub(safe_y).max(1);
                        (
                            other,
                            Rect::new(0, safe_y, sz.width.clamp(1, 6), h.clamp(1, 4)),
                        )
                    } else {
                        // Shrink to 1x1 so placed child popups become out-of-bounds.
                        (pl.output, Rect::new(pl.rect.x, pl.rect.y, 1, 1))
                    };
                    return Input::Place {
                        view: parent,
                        output: target_out,
                        layer: pl.layer,
                        rect,
                    };
                }
            }

            // Bias 2: pick an unplaced popup whose parent is placed & visible
            // so direct popups and depth >= 2 submenus are frequently placed
            // and tested against both bounds clauses.
            let scan_start = next_key.saturating_sub(24).max(1);
            let ready_popups: Vec<ViewKey> = (scan_start..=*next_key)
                .map(ViewKey::new)
                .filter(|&vk| {
                    tree.view(vk)
                        .is_some_and(|v| v.kind == ViewKind::Popup && v.placement.is_none())
                        && tree.parent(vk).is_some_and(|p| {
                            tree.view(p).is_some_and(|pv| pv.placement.is_some())
                                && tree.is_visible(p) == Some(true)
                        })
                })
                .collect();
            if !ready_popups.is_empty() && numbers.chance(40) {
                let vk = numbers.pick(&ready_popups);
                if let Some(parent) = tree.parent(vk)
                    && let Some(ppl) = tree.view(parent).and_then(|v| v.placement)
                {
                    // Still exercise cross-output ParentOutputMismatch 15% of the time.
                    if numbers.chance(15)
                        && let Some(other_out) = tree.outputs().find(|&o| o != ppl.output)
                    {
                        return Input::Place {
                            view: vk,
                            output: other_out,
                            layer: Layer::Overlay,
                            rect: Rect::new(0, 2, 2, 2),
                        };
                    }
                    let (depth, root) = popup_depth_and_root(tree, vk).unwrap_or((1, parent));
                    let out_size = tree.output_size(ppl.output).unwrap_or(Size::new(16, 12));
                    let rect = if depth >= 2
                        && let Some(rpl) = tree.view(root).and_then(|v| v.placement)
                    {
                        submenu_candidate(numbers, ppl.rect, rpl.rect, out_size)
                    } else if numbers.chance(75) {
                        rect_inside(numbers, ppl.rect)
                    } else {
                        numbers.rect(tree, ppl.output)
                    };
                    return Input::Place {
                        view: vk,
                        output: ppl.output,
                        layer: Layer::Overlay,
                        rect,
                    };
                }
            }

            let view = if numbers.chance(55) {
                let live_start = next_key.saturating_sub(24).max(1);
                let live: Vec<ViewKey> = (live_start..=*next_key)
                    .map(ViewKey::new)
                    .filter(|&vk| tree.view(vk).is_some())
                    .collect();
                if live.is_empty() {
                    numbers.view(*next_key)
                } else {
                    numbers.pick(&live)
                }
            } else {
                numbers.view(*next_key)
            };
            let known = tree.view(view);
            let output = match (known.and_then(|_| tree.parent(view)), numbers.below(10)) {
                (Some(parent), 0..=5) => tree
                    .view(parent)
                    .and_then(|v| v.placement.map(|p| p.output))
                    .unwrap_or_else(|| numbers.output(tree, *next_output)),
                (Some(parent), 6..=7) => {
                    let parent_out = tree
                        .view(parent)
                        .and_then(|v| v.placement.map(|p| p.output));
                    tree.outputs()
                        .find(|&o| Some(o) != parent_out)
                        .unwrap_or_else(|| numbers.output(tree, *next_output))
                }
                _ => numbers.output(tree, *next_output),
            };
            let layer = match known {
                Some(v) if numbers.chance(80) => match v.kind {
                    ViewKind::Application => Layer::Application,
                    ViewKind::Shell => {
                        numbers.pick(&[Layer::Background, Layer::Shell, Layer::Overlay])
                    }
                    ViewKind::Popup => Layer::Overlay,
                },
                _ => numbers.pick(&Layer::ALL),
            };
            let rect = match (known, tree.parent(view)) {
                (Some(v), Some(parent))
                    if v.kind == ViewKind::Popup
                        && tree
                            .view(parent)
                            .and_then(|p| p.placement.map(|pl| pl.output))
                            == Some(output)
                        && numbers.chance(70) =>
                {
                    if let Some(parent_rect) = tree
                        .view(parent)
                        .and_then(|p| p.placement.map(|pl| pl.rect))
                    {
                        rect_inside(numbers, parent_rect)
                    } else {
                        numbers.rect(tree, output)
                    }
                }
                _ => numbers.rect(tree, output),
            };
            Input::Place {
                view,
                output,
                layer,
                rect,
            }
        }
        25..=27 => {
            let mut placed_shells = Vec::new();
            for out in tree.outputs() {
                for layer in [Layer::Background, Layer::Shell, Layer::Overlay] {
                    if let Some(order) = tree.stacking_order(out, layer) {
                        for &vk in order {
                            if tree.view(vk).is_some_and(|v| v.kind == ViewKind::Shell) {
                                placed_shells.push(vk);
                            }
                        }
                    }
                }
            }
            if !placed_shells.is_empty() && numbers.chance(60) {
                let layer = if numbers.chance(70) {
                    numbers.pick(&[Layer::Background, Layer::Shell, Layer::Overlay])
                } else {
                    numbers.pick(&Layer::ALL)
                };
                Input::SetShellLayer {
                    view: numbers.pick(&placed_shells),
                    layer,
                }
            } else {
                Input::SetShellLayer {
                    view: numbers.view(*next_key),
                    layer: numbers.pick(&Layer::ALL),
                }
            }
        }
        28..=30 => {
            // Bias hiding a visible Shell view that currently has placed popups
            // to exercise SetVisible(false) cascade-unplace.
            let shell_parents: Vec<ViewKey> = parents_with_placed_popups(tree)
                .into_iter()
                .filter(|&vk| {
                    tree.view(vk).is_some_and(|v| v.kind == ViewKind::Shell)
                        && tree.is_visible(vk) == Some(true)
                })
                .collect();
            if !shell_parents.is_empty() && numbers.chance(60) {
                Input::SetVisible {
                    view: numbers.pick(&shell_parents),
                    visible: false,
                }
            } else {
                let mut shells = Vec::new();
                for out in tree.outputs() {
                    for layer in [Layer::Background, Layer::Shell, Layer::Overlay] {
                        if let Some(order) = tree.stacking_order(out, layer) {
                            for &vk in order {
                                if tree.view(vk).is_some_and(|v| v.kind == ViewKind::Shell) {
                                    shells.push(vk);
                                }
                            }
                        }
                    }
                }
                let view = if !shells.is_empty() && numbers.chance(55) {
                    numbers.pick(&shells)
                } else {
                    numbers.view(*next_key)
                };
                Input::SetVisible {
                    view,
                    visible: numbers.chance(50),
                }
            }
        }
        31..=33 => {
            let output = numbers.output(tree, *next_output);
            let layer = numbers.pick(&Layer::ALL);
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
        34..=35 => {
            let output = numbers.output(tree, *next_output);
            let rect = if numbers.chance(20) {
                None
            } else {
                Some(numbers.rect(tree, output))
            };
            Input::SetReservedArea { output, rect }
        }
        36..=37 => {
            let output = if numbers.chance(70) {
                *next_output += 1;
                OutputKey::new(*next_output)
            } else {
                OutputKey::new(numbers.below(*next_output + 1))
            };
            let size = if numbers.chance(15) {
                Size::new(0, 8)
            } else {
                Size::new(
                    (8 + numbers.below(10)) as u32,
                    (6 + numbers.below(8)) as u32,
                )
            };
            let reserved = if numbers.chance(50) {
                None
            } else if numbers.chance(75) && !size.is_empty() {
                Some(Rect::new(0, 0, size.width, 1))
            } else {
                Some(Rect::new(0, 0, size.width + 2, 2))
            };
            Input::AddOutput {
                output,
                size,
                reserved,
            }
        }
        38..=39 => {
            let output = numbers.output(tree, *next_output);
            let migrate_to = if numbers.chance(50) {
                None
            } else {
                Some(numbers.output(tree, *next_output))
            };
            Input::RemoveOutput { output, migrate_to }
        }
        40 => Input::Destroy {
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
    let mut tree = support::tree_with_config(&OUTPUTS, LIMITS, MAX_OUTPUTS)?;
    let mut numbers = Numbers::new(seed);
    let mut next_key = 0;
    let mut next_output = (OUTPUTS.len() - 1) as u64;
    let mut outcomes = Vec::new();
    for _ in 0..STEPS {
        let input = input(&mut numbers, &tree, &mut next_key, &mut next_output);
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
fn probes(scene: &[kosmo_scene::Placed], size: Size, reserved: Option<Rect>) -> Vec<Point> {
    let mut edges = vec![(0, 0, u64::from(size.width), u64::from(size.height))];
    if let Some(res) = reserved {
        edges.push((res.x, res.y, res.right(), res.bottom()));
    }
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

/// Computes the popup nesting depth and root ancestor key of `view`.
fn popup_depth_and_root(tree: &ViewTree, mut view: ViewKey) -> Checked<(usize, ViewKey)> {
    let mut depth = 0_usize;
    while let Some(parent) = tree.parent(view) {
        depth += 1;
        if depth > MAX_POPUP_DEPTH {
            return Err(format!("popup depth exceeded {MAX_POPUP_DEPTH}"));
        }
        view = parent;
    }
    Ok((depth, view))
}

/// Checks all structural, geometric, role, visibility, popup, reserved-area,
/// and logical-output invariants of `tree`.
fn check_rules(tree: &ViewTree) -> Checked {
    if tree.view_count() > LIMITS.views {
        return Err(format!("{} views", tree.view_count()));
    }
    if tree.output_count() == 0 || tree.output_count() > tree.max_outputs() {
        return Err(format!("{} outputs", tree.output_count()));
    }
    for session in 0..=SESSIONS {
        let count = tree.session_view_count(SessionKey::new(session));
        if count > LIMITS.views_per_session {
            return Err(format!("session {session} has {count} views"));
        }
    }
    let mut seen_placed = BTreeSet::new();
    for output in tree.outputs() {
        let size = tree
            .output_size(output)
            .ok_or_else(|| format!("live output {output:?} missing size"))?;
        let reserved = tree.reserved_area(output);
        if let Some(res) = reserved
            && (res.is_empty() || !res.lies_inside(size))
        {
            return Err(format!("invalid reserved area {res:?} on {output:?}"));
        }
        if tree.stacking_order(output, Layer::Trusted) != Some(&[][..]) {
            return Err(format!("Trusted layer of {output:?} holds a view"));
        }

        let scene: Vec<_> = tree.scene(output).collect();
        if !scene.is_sorted_by_key(|placed| placed.layer) {
            return Err(format!(
                "the layers of {output:?} are out of order: {scene:?}"
            ));
        }

        for layer in Layer::ALL {
            let order = tree
                .stacking_order(output, layer)
                .ok_or_else(|| format!("missing order for {output:?} {layer:?}"))?;
            let visible_in_order: Vec<(ViewKey, Layer, Rect)> = order
                .iter()
                .copied()
                .filter(|view| tree.is_visible(*view) == Some(true))
                .map(|view| {
                    let placement = tree
                        .view(view)
                        .and_then(|v| v.placement)
                        .ok_or_else(|| format!("visible view {view:?} missing placement"))?;
                    Ok((view, placement.layer, placement.rect))
                })
                .collect::<Checked<_>>()?;
            let in_scene: Vec<(ViewKey, Layer, Rect)> = scene
                .iter()
                .filter(|placed| placed.layer == layer)
                .map(|placed| (placed.view, placed.layer, placed.rect))
                .collect();
            if visible_in_order != in_scene {
                return Err(format!(
                    "visible order {visible_in_order:?} != scene {in_scene:?} on {output:?} {layer:?}"
                ));
            }
            for &view_key in order {
                let view = tree
                    .view(view_key)
                    .ok_or_else(|| format!("unknown view {view_key:?} in order"))?;
                let placement = view
                    .placement
                    .ok_or_else(|| format!("unplaced view {view_key:?} in order"))?;
                if placement.output != output
                    || placement.layer != layer
                    || !view.kind.allows_layer(layer)
                    || placement.rect.is_empty()
                    || !placement.rect.lies_inside(size)
                    || reserved.is_some_and(|res| placement.rect.intersects(res))
                    || !seen_placed.insert(view_key)
                {
                    return Err(format!("{view_key:?} breaks placement invariant: {view:?}"));
                }
                if view.kind == ViewKind::Popup {
                    let parent_key = tree
                        .parent(view_key)
                        .ok_or_else(|| format!("popup {view_key:?} missing parent"))?;
                    let parent = tree.view(parent_key).ok_or_else(|| {
                        format!("popup {view_key:?} parent {parent_key:?} missing")
                    })?;
                    if parent.session != view.session || tree.is_visible(parent_key) != Some(true) {
                        return Err(format!(
                            "popup {view_key:?} parent session/visibility broken"
                        ));
                    }
                    let parent_pl = parent
                        .placement
                        .ok_or_else(|| format!("popup {view_key:?} parent unplaced"))?;
                    if parent_pl.output != output {
                        return Err(format!("popup {view_key:?} on wrong output"));
                    }
                    let (depth, root_key) = popup_depth_and_root(tree, view_key)?;
                    if depth == 1 {
                        if !placement.rect.lies_inside_rect(parent_pl.rect) {
                            return Err(format!("direct popup {view_key:?} outside parent"));
                        }
                    } else {
                        let root_rect = tree
                            .view(root_key)
                            .and_then(|v| v.placement.map(|p| p.rect))
                            .ok_or_else(|| format!("popup {view_key:?} root unplaced"))?;
                        if !placement.rect.lies_inside_rect(root_rect)
                            || !placement.rect.touches_or_intersects(parent_pl.rect)
                        {
                            return Err(format!(
                                "submenu popup {view_key:?} outside root/detached"
                            ));
                        }
                    }
                }
            }
        }

        for point in probes(&scene, size, reserved) {
            let top = scene
                .iter()
                .rev()
                .find(|placed| placed.rect.contains(point));
            if tree.hit_test(output, point) != top.map(|placed| placed.view) {
                return Err(format!("the hit test at {point:?} of {output:?}"));
            }
            if reserved.is_some_and(|res| res.contains(point))
                && tree.hit_test(output, point).is_some()
            {
                return Err(format!(
                    "hit_test inside reserved at {point:?} of {output:?}"
                ));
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

    // Verify placed view count, hidden-view occlusion == None, and popup
    // parentage/depth invariants across all live views.
    let mut placed_total = 0_usize;
    for key in 0..=STEPS as u64 + 1 {
        let vk = ViewKey::new(key);
        let Some(view) = tree.view(vk) else {
            continue;
        };
        if view.placement.is_some() {
            placed_total += 1;
        }
        if tree.is_visible(vk) == Some(false) {
            if view.kind != ViewKind::Shell {
                return Err(format!("non-shell view {vk:?} is hidden"));
            }
            if tree.is_occluded(vk, Point::new(0, 0)).is_some() {
                return Err(format!("hidden shell view {vk:?} reported occlusion"));
            }
        }
        if view.kind == ViewKind::Popup {
            let parent_key = tree
                .parent(vk)
                .ok_or_else(|| format!("popup {vk:?} has no parent"))?;
            let parent = tree
                .view(parent_key)
                .ok_or_else(|| format!("popup {vk:?} has dangling parent {parent_key:?}"))?;
            if parent.session != view.session {
                return Err(format!("popup {vk:?} parent session mismatch"));
            }
            let _ = popup_depth_and_root(tree, vk)?;
        }
    }
    if placed_total != seen_placed.len() {
        return Err(format!(
            "{placed_total} placed views, {} in orders",
            seen_placed.len()
        ));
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
            Rejection::IntersectsReservedArea,
            Rejection::MissingParent,
            Rejection::UnknownParent,
            Rejection::ParentSessionMismatch,
            Rejection::PopupDepthExceeded,
            Rejection::ParentNotPlaced,
            Rejection::ParentOutputMismatch,
            Rejection::OutsideParentBounds,
            Rejection::RoleNotAllowed,
            Rejection::ViewNotPlaced,
            Rejection::OutputKeyNotGreater,
            Rejection::OutputsFull,
            Rejection::EmptyOutput,
            Rejection::LastOutputCannotBeRemoved,
            Rejection::InvalidMigrationTarget,
        ])
    );
    assert!(accepted > STEPS * SEEDS.count() / 3, "{accepted} accepted");
    Ok(())
}

fn count_placed_popups(tree: &ViewTree) -> usize {
    tree.outputs()
        .filter_map(|out| tree.stacking_order(out, Layer::Overlay))
        .flat_map(|order| order.iter())
        .filter(|&&vk| tree.parent(vk).is_some())
        .count()
}

#[test]
fn the_rules_of_the_tree_hold_after_every_step_of_a_generated_sequence() -> Checked {
    let mut most = 0_usize;
    let mut accepted_popups = 0_usize;
    let mut accepted_submenus = 0_usize;
    let mut submenu_bounds_rejections_root_half = 0_usize;
    let mut submenu_bounds_rejections_parent_half = 0_usize;
    let mut parent_move_cascades = 0_usize;
    let mut parent_hide_cascades = 0_usize;
    for seed in SEEDS {
        run(seed, |before, input, outcome, after| {
            if let Err(broken) = check_rules(after) {
                panic!("seed {seed}: after {input:?} gave {outcome:?}: {broken}");
            }
            let before_popups = count_placed_popups(before);
            let after_popups = count_placed_popups(after);
            match (input, outcome) {
                (Input::Place { view, .. }, Outcome::Accepted) => {
                    if before
                        .view(*view)
                        .is_some_and(|v| v.kind == ViewKind::Popup)
                    {
                        accepted_popups += 1;
                        if popup_depth_and_root(after, *view).is_ok_and(|(d, _)| d >= 2) {
                            accepted_submenus += 1;
                        }
                    } else if after_popups < before_popups {
                        parent_move_cascades += 1;
                    }
                }
                (
                    Input::Place { view, rect, .. },
                    Outcome::Rejected(Rejection::OutsideParentBounds),
                ) => {
                    if before
                        .view(*view)
                        .is_some_and(|v| v.kind == ViewKind::Popup)
                        && let Ok((d, root_key)) = popup_depth_and_root(before, *view)
                        && d >= 2
                        && let Some(parent_key) = before.parent(*view)
                        && let Some(ppl) = before.view(parent_key).and_then(|v| v.placement)
                        && let Some(rpl) = before.view(root_key).and_then(|v| v.placement)
                    {
                        let inside_root = rect.lies_inside_rect(rpl.rect);
                        let touches_parent = rect.touches_or_intersects(ppl.rect);
                        if !inside_root && touches_parent {
                            submenu_bounds_rejections_root_half += 1;
                        } else if inside_root && !touches_parent {
                            submenu_bounds_rejections_parent_half += 1;
                        }
                    }
                }
                (Input::SetVisible { visible: false, .. }, Outcome::Accepted)
                    if after_popups < before_popups =>
                {
                    parent_hide_cascades += 1;
                }
                _ => {}
            }
            for output in after.outputs() {
                most = most.max(after.scene(output).count());
            }
        })?;
    }
    assert!(most >= 4, "at most {most} views in a scene");
    assert!(accepted_popups > 0, "no accepted popup placements");
    assert!(accepted_submenus > 0, "no accepted submenu placements");
    assert!(
        submenu_bounds_rejections_root_half > 0,
        "no depth >= 2 submenu root-bounds half rejections"
    );
    assert!(
        submenu_bounds_rejections_parent_half > 0,
        "no depth >= 2 submenu parent-touch half rejections"
    );
    assert!(
        parent_move_cascades > 0,
        "no parent-move popup cascade unplaces"
    );
    assert!(
        parent_hide_cascades > 0,
        "no parent-hide popup cascade unplaces"
    );
    Ok(())
}

#[test]
fn the_same_inputs_give_the_same_outcomes_and_the_same_scene() -> Checked {
    for seed in SEEDS {
        let (outcomes, tree) = run(seed, |_, _, _, _| {})?;
        let (again, other) = run(seed, |_, _, _, _| {})?;
        assert_eq!(outcomes, again, "seed {seed}");
        assert_eq!(tree, other, "seed {seed}");
        for output in tree.outputs() {
            assert!(tree.scene(output).eq(other.scene(output)), "seed {seed}");
        }
    }
    Ok(())
}
