//! Trusted reserved screen areas: non-trusted placements intersecting an
//! output's reserved area are rejected without clipping, reserved-area
//! configuration rejects empty/out-of-bounds/conflicting rectangles, and a
//! fixed-seed property test checks that every output maintains a valid
//! reserved area that application and shell content never enters.

mod support;

use kosmo_scene::{
    ConfigError, Input, Layer, Limits, Outcome, OutputConfig, OutputKey, Point, Rect, Rejection,
    SessionKey, Size, ViewKey, ViewKind, ViewTree,
};
use support::{
    Checked, LIMITS, OUTPUT, SECOND, SECOND_SIZE, SIZE, accept_all, add_output, app, place,
    place_on, popup, set_reserved, set_visible, shell, tree_with_config, view,
};

/// Fixed seeds for the reserved-area property test (64 seeds).
const RESERVED_PROPERTY_SEEDS: std::ops::Range<u64> = 1..65;
/// Fixed step count per seed (64 * 300 = 19,200 steps).
const RESERVED_PROPERTY_STEPS: usize = 300;
/// Sessions used by the reserved-area property generator.
const PROP_SESSIONS: u64 = 4;
/// View limits used by the reserved-area property test.
const PROP_LIMITS: Limits = Limits {
    views: 10,
    views_per_session: 4,
};
/// Maximum simultaneous outputs used by the reserved-area property test.
const PROP_MAX_OUTPUTS: usize = 4;

/// Deterministic xorshift64 generator for property sequences.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Rng {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, bound: u64) -> u64 {
        self.next() % bound
    }

    fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }

    fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.below(items.len() as u64) as usize]
    }
}

#[test]
fn new_with_config_validates_reserved_areas_and_output_limits() -> Checked {
    let top_bar = Rect::new(0, 0, 800, 24);
    let side_bar = Rect::new(0, 0, 32, 400);
    let tree = tree_with_config(
        &[
            OutputConfig::new(SIZE, Some(top_bar)),
            OutputConfig::new(SECOND_SIZE, Some(side_bar)),
        ],
        LIMITS,
        3,
    )?;
    assert_eq!(tree.output_size(OUTPUT), Some(SIZE));
    assert_eq!(tree.reserved_area(OUTPUT), Some(top_bar));
    assert_eq!(tree.output_size(SECOND), Some(SECOND_SIZE));
    assert_eq!(tree.reserved_area(SECOND), Some(side_bar));
    assert_eq!(tree.reserved_area(OutputKey::new(2)), None);
    assert_eq!(tree.max_outputs(), 3);
    assert_eq!(tree.output_count(), 2);
    // Exact boundary: max_outputs == outputs.len() succeeds.
    let exact = tree_with_config(&[OutputConfig::unreserved(SIZE)], LIMITS, 1)?;
    assert_eq!(exact.max_outputs(), 1);
    assert_eq!(exact.output_count(), 1);

    // Invalid configurations fail with exact ConfigError variants in order.
    assert_eq!(
        ViewTree::new_with_config(&[], LIMITS, 4),
        Err(ConfigError::NoOutput)
    );
    assert_eq!(
        ViewTree::new_with_config(&[OutputConfig::unreserved(Size::new(0, 480))], LIMITS, 4),
        Err(ConfigError::EmptyOutput(OUTPUT))
    );
    assert_eq!(
        ViewTree::new_with_config(
            &[
                OutputConfig::unreserved(SIZE),
                OutputConfig::new(SECOND_SIZE, Some(Rect::new(0, 0, 0, 24))),
            ],
            LIMITS,
            4
        ),
        Err(ConfigError::EmptyReservedArea(SECOND))
    );
    assert_eq!(
        ViewTree::new_with_config(
            &[OutputConfig::new(SIZE, Some(Rect::new(0, 0, 801, 24)))],
            LIMITS,
            4
        ),
        Err(ConfigError::ReservedAreaOutsideOutput(OUTPUT))
    );
    assert_eq!(
        ViewTree::new_with_config(
            &[OutputConfig::new(SIZE, Some(top_bar))],
            Limits {
                views: 0,
                views_per_session: 1,
            },
            4
        ),
        Err(ConfigError::ZeroLimit)
    );
    assert_eq!(
        ViewTree::new_with_config(
            &[OutputConfig::new(SIZE, Some(top_bar))],
            Limits {
                views: 1,
                views_per_session: 0,
            },
            4
        ),
        Err(ConfigError::ZeroLimit)
    );
    assert_eq!(
        ViewTree::new_with_config(
            &[
                OutputConfig::unreserved(SIZE),
                OutputConfig::unreserved(SECOND_SIZE),
            ],
            LIMITS,
            1
        ),
        Err(ConfigError::OutputsLimitTooSmall)
    );
    assert_eq!(
        ViewTree::new_with_config(&[OutputConfig::unreserved(SIZE)], LIMITS, 0),
        Err(ConfigError::OutputsLimitTooSmall)
    );

    // Multi-error inputs report the first problem in ConfigError declaration order:
    // NoOutput -> EmptyOutput -> ZeroLimit -> EmptyReservedArea ->
    // ReservedAreaOutsideOutput -> OutputsLimitTooSmall.
    let zero_limits = Limits {
        views: 0,
        views_per_session: 1,
    };
    assert_eq!(
        ViewTree::new_with_config(
            &[OutputConfig::new(
                Size::new(0, 10),
                Some(Rect::new(0, 0, 0, 0)),
            )],
            zero_limits,
            0,
        ),
        Err(ConfigError::EmptyOutput(OUTPUT))
    );
    assert_eq!(
        ViewTree::new_with_config(
            &[OutputConfig::new(SIZE, Some(Rect::new(0, 0, 0, 10)))],
            zero_limits,
            0,
        ),
        Err(ConfigError::ZeroLimit)
    );
    assert_eq!(
        ViewTree::new_with_config(
            &[
                OutputConfig::new(SIZE, Some(Rect::new(0, 0, 900, 10))),
                OutputConfig::new(SECOND_SIZE, Some(Rect::new(0, 0, 0, 10))),
            ],
            LIMITS,
            1,
        ),
        Err(ConfigError::EmptyReservedArea(SECOND))
    );
    assert_eq!(
        ViewTree::new_with_config(
            &[OutputConfig::new(SIZE, Some(Rect::new(0, 0, 900, 10)))],
            LIMITS,
            0,
        ),
        Err(ConfigError::ReservedAreaOutsideOutput(OUTPUT))
    );
    Ok(())
}

#[test]
fn placement_disjoint_from_or_touching_reserved_area_is_accepted() -> Checked {
    // Centered reserved strip so we can place adjacent views on all four sides.
    let reserved = Rect::new(200, 100, 100, 80);
    let mut tree = tree_with_config(&[OutputConfig::new(SIZE, Some(reserved))], LIMITS, 4)?;
    accept_all(
        &mut tree,
        [
            app(1, 1),
            app(2, 1),
            shell(3, 2),
            shell(4, 2),
            popup(5, 1, 1),
        ],
    )?;

    // Touching each edge of `reserved` without overlapping a single pixel.
    let above = Rect::new(200, 0, 100, 100);
    let below = Rect::new(200, 180, 100, 300);
    let left = Rect::new(0, 100, 200, 80);
    let right = Rect::new(300, 100, 500, 80);
    let child_popup = Rect::new(210, 10, 80, 90);

    accept_all(
        &mut tree,
        [
            place(1, Layer::Application, above),
            place(2, Layer::Application, below),
            place(3, Layer::Background, left),
            place(4, Layer::Overlay, right),
            place(5, Layer::Overlay, child_popup),
        ],
    )?;

    // Every pixel inside the reserved area has no hit target.
    for point in [
        Point::new(200, 100),
        Point::new(299, 100),
        Point::new(200, 179),
        Point::new(299, 179),
        Point::new(250, 140),
    ] {
        assert_eq!(tree.hit_test(OUTPUT, point), None, "{point:?}");
    }
    // Pixels directly outside the reserved edges hit the adjacent views.
    assert_eq!(tree.hit_test(OUTPUT, Point::new(250, 99)), Some(view(5)));
    assert_eq!(tree.hit_test(OUTPUT, Point::new(250, 180)), Some(view(2)));
    assert_eq!(tree.hit_test(OUTPUT, Point::new(199, 140)), Some(view(3)));
    assert_eq!(tree.hit_test(OUTPUT, Point::new(300, 140)), Some(view(4)));
    Ok(())
}

#[test]
fn non_trusted_placement_intersecting_reserved_area_is_rejected_without_clipping() -> Checked {
    let reserved = Rect::new(200, 100, 100, 80); // x: [200, 300), y: [100, 180)
    let mut tree = tree_with_config(&[OutputConfig::new(SIZE, Some(reserved))], LIMITS, 4)?;
    accept_all(&mut tree, [app(1, 1), shell(2, 2), popup(3, 1, 1)])?;
    // Place app 1 safely below reserved so popup 3 has a live parent.
    accept_all(
        &mut tree,
        [place(1, Layer::Application, Rect::new(0, 180, 800, 300))],
    )?;

    let before = tree.clone();
    // 1-pixel intrusions from each side, interior, and full-output overlap.
    let overlapping = [
        Rect::new(200, 0, 100, 101),   // intrudes top edge by 1 px
        Rect::new(200, 179, 100, 100), // intrudes bottom edge by 1 px
        Rect::new(0, 100, 201, 80),    // intrudes left edge by 1 px
        Rect::new(299, 100, 100, 80),  // intrudes right edge by 1 px
        Rect::new(240, 130, 10, 10),   // strictly inside reserved
        Rect::new(0, 0, 800, 480),     // encloses reserved
    ];
    for rect in overlapping {
        assert_eq!(
            tree.step(place(1, Layer::Application, rect)),
            Outcome::Rejected(Rejection::IntersectsReservedArea),
            "app {rect:?}"
        );
        assert_eq!(tree, before);
        for layer in [Layer::Background, Layer::Shell, Layer::Overlay] {
            assert_eq!(
                tree.step(place(2, layer, rect)),
                Outcome::Rejected(Rejection::IntersectsReservedArea),
                "shell {layer:?} {rect:?}"
            );
            assert_eq!(tree, before);
        }
    }
    // Popup intersecting reserved is rejected before OutsideParentBounds.
    assert_eq!(
        tree.step(place(3, Layer::Overlay, Rect::new(200, 179, 50, 20))),
        Outcome::Rejected(Rejection::IntersectsReservedArea)
    );
    assert_eq!(tree, before);
    Ok(())
}

#[test]
fn set_reserved_area_accepts_disjoint_and_rejects_invalid_or_overlapping() -> Checked {
    let mut tree = tree_with_config(&[OutputConfig::unreserved(SIZE)], LIMITS, 4)?;
    accept_all(
        &mut tree,
        [
            app(1, 1),
            shell(2, 2),
            popup(3, 1, 1),
            place(1, Layer::Application, Rect::new(0, 40, 800, 400)),
            place(2, Layer::Shell, Rect::new(0, 440, 800, 40)),
            place(3, Layer::Overlay, Rect::new(10, 50, 100, 60)),
            // Hide shell view 2: its saved placement at y=[440,480) must still
            // block conflicting reserved areas so re-showing cannot enter the
            // reserved area.
            set_visible(2, false),
        ],
    )?;

    // Setting a top bar disjoint from all placed views succeeds.
    let top_bar = Rect::new(0, 0, 800, 40);
    assert_eq!(
        tree.step(set_reserved(OUTPUT, Some(top_bar))),
        Outcome::Accepted
    );
    assert_eq!(tree.reserved_area(OUTPUT), Some(top_bar));

    let before = tree.clone();
    // Unknown output, empty rect, outside output, overlapping visible app,
    // overlapping hidden shell, and overlapping popup all fail without mutation.
    for (input, reason) in [
        (
            set_reserved(SECOND, Some(top_bar)),
            Rejection::UnknownOutput,
        ),
        (
            set_reserved(OUTPUT, Some(Rect::new(0, 0, 0, 24))),
            Rejection::EmptyRect,
        ),
        (
            set_reserved(OUTPUT, Some(Rect::new(0, 0, 800, 0))),
            Rejection::EmptyRect,
        ),
        (
            set_reserved(OUTPUT, Some(Rect::new(0, 0, 801, 24))),
            Rejection::OutsideOutput,
        ),
        (
            set_reserved(OUTPUT, Some(Rect::new(0, 0, 800, 41))),
            Rejection::IntersectsReservedArea,
        ),
        (
            set_reserved(OUTPUT, Some(Rect::new(0, 440, 100, 20))),
            Rejection::IntersectsReservedArea,
        ),
        (
            set_reserved(OUTPUT, Some(Rect::new(20, 60, 20, 20))),
            Rejection::IntersectsReservedArea,
        ),
    ] {
        assert_eq!(tree.step(input), Outcome::Rejected(reason));
        assert_eq!(tree, before);
    }

    // Clearing reserved area to None succeeds and allows full-output placement.
    assert_eq!(tree.step(set_reserved(OUTPUT, None)), Outcome::Accepted);
    assert_eq!(tree.reserved_area(OUTPUT), None);
    assert_eq!(
        tree.step(place(1, Layer::Application, Rect::new(0, 0, 800, 480))),
        Outcome::Accepted
    );
    Ok(())
}

#[test]
fn reserved_area_check_order_follows_placement_rules() -> Checked {
    let reserved = Rect::new(0, 0, 800, 24);
    let mut tree = tree_with_config(&[OutputConfig::new(SIZE, Some(reserved))], LIMITS, 4)?;
    accept_all(&mut tree, [app(1, 1), popup(2, 1, 1)])?;
    let before = tree.clone();
    // Popup 2 has an unplaced parent; empty/outside/reserved checks precede
    // parent-placement checks.
    for (input, reason) in [
        (
            place(2, Layer::Application, Rect::new(0, 0, 0, 0)),
            Rejection::LayerNotAllowed,
        ),
        (
            place(2, Layer::Overlay, Rect::new(0, 0, 0, 10)),
            Rejection::EmptyRect,
        ),
        (
            place(2, Layer::Overlay, Rect::new(0, 0, 801, 10)),
            Rejection::OutsideOutput,
        ),
        (
            place(2, Layer::Overlay, Rect::new(0, 0, 50, 20)),
            Rejection::IntersectsReservedArea,
        ),
        (
            place(2, Layer::Overlay, Rect::new(0, 30, 50, 20)),
            Rejection::ParentNotPlaced,
        ),
    ] {
        assert_eq!(tree.step(input), Outcome::Rejected(reason));
        assert_eq!(tree, before);
    }
    Ok(())
}

#[test]
fn reserved_area_near_u32_max_coordinates_does_not_overflow() -> Checked {
    let side = u32::MAX;
    let reserved = Rect::new(side - 20, side - 20, 20, 20);
    let mut tree = tree_with_config(
        &[OutputConfig::new(Size::new(side, side), Some(reserved))],
        LIMITS,
        4,
    )?;
    accept_all(&mut tree, [app(1, 1)])?;
    let before = tree.clone();
    assert_eq!(
        tree.step(place(
            1,
            Layer::Application,
            Rect::new(side - 21, side - 21, 2, 2)
        )),
        Outcome::Rejected(Rejection::IntersectsReservedArea)
    );
    assert_eq!(tree, before);
    assert_eq!(
        tree.step(place(
            1,
            Layer::Application,
            Rect::new(0, 0, side - 20, side)
        )),
        Outcome::Accepted
    );
    Ok(())
}

/// Generates a random non-empty valid reserved rectangle inside `size`.
fn random_valid_reserved(rng: &mut Rng, size: Size) -> Rect {
    let w = u64::from(size.width);
    let h = u64::from(size.height);
    match rng.below(4) {
        0 => Rect::new(0, 0, size.width, (1 + rng.below(h.min(4))) as u32),
        1 => {
            let bh = (1 + rng.below(h.min(4))) as u32;
            Rect::new(0, size.height - bh, size.width, bh)
        }
        2 => Rect::new(0, 0, (1 + rng.below(w.min(4))) as u32, size.height),
        _ => {
            let x = rng.below(w) as u32;
            let y = rng.below(h) as u32;
            let rw = (1 + rng.below((w - u64::from(x)).min(4))) as u32;
            let rh = (1 + rng.below((h - u64::from(y)).min(4))) as u32;
            Rect::new(x, y, rw, rh)
        }
    }
}

/// Computes popup nesting depth and root ancestor key of `view`.
fn prop_popup_depth_and_root(tree: &ViewTree, mut view: ViewKey) -> (usize, ViewKey) {
    let mut depth = 0_usize;
    while depth <= kosmo_scene::MAX_POPUP_DEPTH
        && let Some(parent) = tree.parent(view)
    {
        depth += 1;
        view = parent;
    }
    (depth, view)
}

/// Returns live placed views that currently have at least one placed descendant popup.
fn placed_parents_with_popups(tree: &ViewTree) -> Vec<ViewKey> {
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
fn rect_inside(rng: &mut Rng, bounds: Rect) -> Rect {
    let bw = u64::from(bounds.width);
    let bh = u64::from(bounds.height);
    let dx = rng.below(bw) as u32;
    let dy = rng.below(bh) as u32;
    let rw = (1 + rng.below(bw - u64::from(dx))) as u32;
    let rh = (1 + rng.below(bh - u64::from(dy))) as u32;
    Rect::new(bounds.x + dx, bounds.y + dy, rw, rh)
}

/// Generates a submenu rect targeting valid edge-touching inside `root`,
/// touching `parent` while extending beyond `root` (inside `out_size`), or
/// lying inside `root` while detached from `parent`.
fn submenu_candidate(rng: &mut Rng, parent: Rect, root: Rect, out_size: Size) -> Rect {
    match rng.below(4) {
        // Mode 0: valid submenu touching parent inside root (when space exists).
        0 => {
            if parent.right() < root.right() {
                let max_w = (root.right() - parent.right()) as u32;
                let w = (1 + rng.below(u64::from(max_w))) as u32;
                Rect::new(
                    parent.right() as u32,
                    parent.y,
                    w,
                    parent.height.clamp(1, 2),
                )
            } else if parent.x > root.x {
                let max_w = parent.x - root.x;
                let w = (1 + rng.below(u64::from(max_w))) as u32;
                Rect::new(parent.x - w, parent.y, w, parent.height.clamp(1, 2))
            } else if parent.bottom() < root.bottom() {
                let max_h = (root.bottom() - parent.bottom()) as u32;
                let h = (1 + rng.below(u64::from(max_h))) as u32;
                Rect::new(
                    parent.x,
                    parent.bottom() as u32,
                    parent.width.clamp(1, 2),
                    h,
                )
            } else {
                rect_inside(rng, parent)
            }
        }
        // Mode 1: touches parent AND fits output, but extends 1 px outside root.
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
        // Mode 2: lies strictly inside root, but detached from parent by >= 1 px.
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
                .unwrap_or_else(|| rect_inside(rng, root))
        }
        _ => rect_inside(rng, parent),
    }
}

/// Generates a random non-empty reserved area inside `size`, occasionally
/// covering the entire output so migration unplace is also exercised.
fn random_valid_reserved_or_full(rng: &mut Rng, size: Size) -> Rect {
    if rng.chance(5) {
        return Rect::new(0, 0, size.width, size.height);
    }
    random_valid_reserved(rng, size)
}

/// Generates one step input covering all 11 Input variants while keeping every
/// initial and added output equipped with a non-empty valid reserved area, with
/// bias toward popup placement, submenu boundaries, parent move/hide cascades,
/// and full-reserved migrations.
fn next_property_input(
    rng: &mut Rng,
    tree: &ViewTree,
    next_view: &mut u64,
    next_output: &mut u64,
) -> Input {
    let live_outputs: Vec<OutputKey> = tree.outputs().collect();
    let pick_output = |rng: &mut Rng| {
        if !live_outputs.is_empty() && rng.chance(85) {
            rng.pick(&live_outputs)
        } else {
            OutputKey::new(rng.below(*next_output + 2))
        }
    };
    let pick_view = |rng: &mut Rng, next_v: u64| {
        if rng.chance(75) {
            ViewKey::new(next_v.saturating_sub(rng.below(8)))
        } else {
            ViewKey::new(rng.below(next_v + 2))
        }
    };

    match rng.below(34) {
        0..=4 => {
            let view_key = if rng.chance(85) {
                *next_view += 1;
                ViewKey::new(*next_view)
            } else {
                pick_view(rng, *next_view)
            };
            let kind = match rng.below(10) {
                0..=4 => ViewKind::Application,
                5..=8 => ViewKind::Shell,
                _ => ViewKind::Popup,
            };
            Input::Register {
                view: view_key,
                session: SessionKey::new(rng.below(PROP_SESSIONS)),
                kind,
            }
        }
        5..=8 => {
            let view_key = if rng.chance(85) {
                *next_view += 1;
                ViewKey::new(*next_view)
            } else {
                pick_view(rng, *next_view)
            };
            let mut placed_popups = Vec::new();
            let mut placed_roots = Vec::new();
            for out in &live_outputs {
                for layer in [
                    Layer::Background,
                    Layer::Application,
                    Layer::Shell,
                    Layer::Overlay,
                ] {
                    if let Some(order) = tree.stacking_order(*out, layer) {
                        for &vk in order {
                            if tree.parent(vk).is_some() {
                                placed_popups.push(vk);
                            } else {
                                placed_roots.push(vk);
                            }
                        }
                    }
                }
            }
            let parent = if !placed_popups.is_empty() && rng.chance(45) {
                rng.pick(&placed_popups)
            } else if !placed_roots.is_empty() && rng.chance(60) {
                rng.pick(&placed_roots)
            } else {
                pick_view(rng, *next_view)
            };
            let session = match tree.view(parent) {
                Some(v) if rng.chance(85) => v.session,
                _ => SessionKey::new(rng.below(PROP_SESSIONS)),
            };
            Input::RegisterPopup {
                view: view_key,
                session,
                parent,
            }
        }
        9..=18 => {
            // Bias 1: move or shrink a parent that owns placed descendant popups.
            let parents_with_popups = placed_parents_with_popups(tree);
            if !parents_with_popups.is_empty() && rng.chance(25) {
                let parent = rng.pick(&parents_with_popups);
                if let Some(v) = tree.view(parent)
                    && let Some(pl) = v.placement
                {
                    let (target_out, rect) = if live_outputs.len() > 1 && rng.chance(40) {
                        let other = live_outputs
                            .iter()
                            .copied()
                            .find(|&o| o != pl.output)
                            .unwrap_or(pl.output);
                        let sz = tree.output_size(other).unwrap_or(Size::new(8, 8));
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
                            Rect::new(0, safe_y, sz.width.clamp(1, 4), h.clamp(1, 4)),
                        )
                    } else {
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
            // Bias 2: place an unplaced popup whose parent is placed & visible.
            let scan_start = next_view.saturating_sub(24).max(1);
            let ready_popups: Vec<ViewKey> = (scan_start..=*next_view)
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
            if !ready_popups.is_empty() && rng.chance(45) {
                let vk = rng.pick(&ready_popups);
                if let Some(parent) = tree.parent(vk)
                    && let Some(ppl) = tree.view(parent).and_then(|v| v.placement)
                {
                    let (depth, root) = prop_popup_depth_and_root(tree, vk);
                    let out_size = tree.output_size(ppl.output).unwrap_or(Size::new(16, 12));
                    let rect = if depth >= 2
                        && let Some(rpl) = tree.view(root).and_then(|v| v.placement)
                    {
                        submenu_candidate(rng, ppl.rect, rpl.rect, out_size)
                    } else if rng.chance(40) {
                        Rect::new(ppl.rect.x, ppl.rect.y, 1, 1)
                    } else {
                        rect_inside(rng, ppl.rect)
                    };
                    return Input::Place {
                        view: vk,
                        output: ppl.output,
                        layer: Layer::Overlay,
                        rect,
                    };
                }
            }

            let view_key = pick_view(rng, *next_view);
            let output = pick_output(rng);
            let layer = match tree.view(view_key) {
                Some(known) if rng.chance(85) => match known.kind {
                    ViewKind::Application => Layer::Application,
                    ViewKind::Shell => rng.pick(&[Layer::Background, Layer::Shell, Layer::Overlay]),
                    ViewKind::Popup => Layer::Overlay,
                },
                _ => rng.pick(&Layer::ALL),
            };
            let rect = match tree.output_size(output) {
                Some(size) if rng.chance(80) => {
                    let w = u64::from(size.width);
                    let h = u64::from(size.height);
                    let x = rng.below(w) as u32;
                    let y = rng.below(h) as u32;
                    let rw = (1 + rng.below(w - u64::from(x))) as u32;
                    let rh = (1 + rng.below(h - u64::from(y))) as u32;
                    Rect::new(x, y, rw, rh)
                }
                _ => Rect::new(
                    rng.below(20) as u32,
                    rng.below(16) as u32,
                    rng.below(14) as u32,
                    rng.below(12) as u32,
                ),
            };
            Input::Place {
                view: view_key,
                output,
                layer,
                rect,
            }
        }
        19..=20 => Input::SetShellLayer {
            view: pick_view(rng, *next_view),
            layer: rng.pick(&Layer::ALL),
        },
        21..=22 => {
            let shell_parents: Vec<ViewKey> = placed_parents_with_popups(tree)
                .into_iter()
                .filter(|&vk| {
                    tree.view(vk).is_some_and(|v| v.kind == ViewKind::Shell)
                        && tree.is_visible(vk) == Some(true)
                })
                .collect();
            if !shell_parents.is_empty() && rng.chance(60) {
                Input::SetVisible {
                    view: rng.pick(&shell_parents),
                    visible: false,
                }
            } else {
                Input::SetVisible {
                    view: pick_view(rng, *next_view),
                    visible: rng.chance(50),
                }
            }
        }
        23..=24 => {
            let output = pick_output(rng);
            let layer = rng.pick(&Layer::ALL);
            let mut order = tree
                .stacking_order(output, layer)
                .unwrap_or_default()
                .to_vec();
            for at in (1..order.len()).rev() {
                let other = rng.below(at as u64 + 1) as usize;
                order.swap(at, other);
            }
            if rng.chance(25) {
                order.push(pick_view(rng, *next_view));
            }
            Input::StackingOrder {
                output,
                layer,
                order,
            }
        }
        25..=26 => {
            // Always keep a non-empty reserved area (never None) in this
            // property test so every live output retains a valid reserved rect.
            let output = pick_output(rng);
            let rect = match tree.output_size(output) {
                Some(size) if rng.chance(75) => random_valid_reserved_or_full(rng, size),
                _ => Rect::new(
                    rng.below(20) as u32,
                    rng.below(16) as u32,
                    rng.below(8) as u32,
                    rng.below(8) as u32,
                ),
            };
            Input::SetReservedArea {
                output,
                rect: Some(rect),
            }
        }
        27..=28 => {
            let out_key = if rng.chance(85) {
                *next_output += 1;
                OutputKey::new(*next_output)
            } else {
                OutputKey::new(rng.below(*next_output + 1))
            };
            let size = Size::new((6 + rng.below(12)) as u32, (6 + rng.below(10)) as u32);
            let reserved = if rng.chance(85) {
                Some(random_valid_reserved_or_full(rng, size))
            } else {
                Some(Rect::new(0, 0, size.width + 1, 2))
            };
            Input::AddOutput {
                output: out_key,
                size,
                reserved,
            }
        }
        29..=30 => {
            let output = pick_output(rng);
            let migrate_to = if rng.chance(50) {
                None
            } else {
                Some(pick_output(rng))
            };
            Input::RemoveOutput { output, migrate_to }
        }
        31..=32 => Input::Destroy {
            view: pick_view(rng, *next_view),
        },
        _ => Input::CloseSession {
            session: SessionKey::new(rng.below(PROP_SESSIONS + 1)),
        },
    }
}

/// Checks all reserved-area and popup-containment invariants across every live
/// output after a step, verifying every pixel in each reserved area returns
/// `hit_test == None`.
fn check_reserved_invariants(tree: &ViewTree) -> Checked {
    if tree.output_count() == 0 || tree.output_count() > tree.max_outputs() {
        return Err(format!("invalid output count {}", tree.output_count()));
    }
    for output in tree.outputs() {
        let size = tree
            .output_size(output)
            .ok_or_else(|| format!("missing size for {output:?}"))?;
        let reserved = tree
            .reserved_area(output)
            .ok_or_else(|| format!("missing reserved area on {output:?}"))?;
        if reserved.is_empty() || !reserved.lies_inside(size) {
            return Err(format!("invalid reserved area {reserved:?} on {output:?}"));
        }
        if tree.stacking_order(output, Layer::Trusted) != Some(&[][..]) {
            return Err(format!("trusted layer not empty on {output:?}"));
        }
        // Every placed view on this output (visible or hidden) must lie inside
        // the output and have zero intersection with `reserved`; placed popups
        // must also keep valid visible parents and bounds.
        for layer in Layer::ALL {
            let order = tree
                .stacking_order(output, layer)
                .ok_or_else(|| format!("missing order on {output:?}"))?;
            for &view_key in order {
                let view = tree
                    .view(view_key)
                    .ok_or_else(|| format!("unknown view {view_key:?} in order"))?;
                let placement = view
                    .placement
                    .ok_or_else(|| format!("unplaced view {view_key:?} in order"))?;
                if placement.layer == Layer::Trusted {
                    return Err(format!("client view {view_key:?} in Trusted"));
                }
                if !placement.rect.lies_inside(size) {
                    return Err(format!(
                        "view {view_key:?} rect {:?} outside {size:?}",
                        placement.rect
                    ));
                }
                if placement.rect.intersects(reserved) {
                    return Err(format!(
                        "view {view_key:?} rect {:?} intersects reserved {reserved:?}",
                        placement.rect
                    ));
                }
                if view.kind == ViewKind::Popup {
                    let parent = tree
                        .parent(view_key)
                        .ok_or_else(|| format!("popup {view_key:?} missing parent"))?;
                    if tree.is_visible(parent) != Some(true) {
                        return Err(format!("popup {view_key:?} placed under hidden parent"));
                    }
                    let ppl = tree
                        .view(parent)
                        .and_then(|v| v.placement)
                        .ok_or_else(|| format!("popup {view_key:?} parent unplaced"))?;
                    if ppl.output != output {
                        return Err(format!("popup {view_key:?} on wrong output"));
                    }
                    let (depth, root) = prop_popup_depth_and_root(tree, view_key);
                    if depth == 1 {
                        if !placement.rect.lies_inside_rect(ppl.rect) {
                            return Err(format!("popup {view_key:?} outside parent"));
                        }
                    } else {
                        let rpl = tree
                            .view(root)
                            .and_then(|v| v.placement)
                            .ok_or_else(|| format!("submenu {view_key:?} root unplaced"))?;
                        if !placement.rect.lies_inside_rect(rpl.rect)
                            || !placement.rect.touches_or_intersects(ppl.rect)
                        {
                            return Err(format!("submenu {view_key:?} outside root or detached"));
                        }
                    }
                }
            }
        }
        // Verify EVERY pixel inside the reserved area has hit_test == None.
        let right_end = reserved.right() as u32;
        let bottom_end = reserved.bottom() as u32;
        for y in reserved.y..bottom_end {
            for x in reserved.x..right_end {
                let pt = Point::new(x, y);
                if let Some(hit) = tree.hit_test(output, pt) {
                    return Err(format!(
                        "hit_test({output:?}, {pt:?}) returned {hit:?} inside reserved {reserved:?}"
                    ));
                }
            }
        }
    }
    Ok(())
}

/// Coverage counters collected during a reserved-area property sequence.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct PropStats {
    reserved_rejections: usize,
    accepted_popup_placements: usize,
    accepted_submenu_placements: usize,
    submenu_bounds_rejections_root_half: usize,
    submenu_bounds_rejections_parent_half: usize,
    parent_move_cascade_unplaces: usize,
    parent_hide_cascade_unplaces: usize,
    migration_fitted: usize,
    migration_full_reserved_unplaced: usize,
}

impl PropStats {
    fn add(&mut self, other: PropStats) {
        self.reserved_rejections += other.reserved_rejections;
        self.accepted_popup_placements += other.accepted_popup_placements;
        self.accepted_submenu_placements += other.accepted_submenu_placements;
        self.submenu_bounds_rejections_root_half += other.submenu_bounds_rejections_root_half;
        self.submenu_bounds_rejections_parent_half += other.submenu_bounds_rejections_parent_half;
        self.parent_move_cascade_unplaces += other.parent_move_cascade_unplaces;
        self.parent_hide_cascade_unplaces += other.parent_hide_cascade_unplaces;
        self.migration_fitted += other.migration_fitted;
        self.migration_full_reserved_unplaced += other.migration_full_reserved_unplaced;
    }
}

fn count_placed_popups(tree: &ViewTree) -> usize {
    tree.outputs()
        .filter_map(|out| tree.stacking_order(out, Layer::Overlay))
        .flat_map(|order| order.iter())
        .filter(|&&vk| tree.parent(vk).is_some())
        .count()
}

/// Runs one deterministic reserved-area property sequence of 300 steps.
fn run_reserved_property(
    seed: u64,
    verify_invariants: bool,
) -> Checked<(Vec<Outcome>, ViewTree, PropStats)> {
    let initial = [
        OutputConfig::new(Size::new(16, 12), Some(Rect::new(0, 0, 16, 2))),
        OutputConfig::new(Size::new(12, 10), Some(Rect::new(0, 0, 2, 10))),
    ];
    let mut tree = tree_with_config(&initial, PROP_LIMITS, PROP_MAX_OUTPUTS)?;
    check_reserved_invariants(&tree)?;

    let mut rng = Rng::new(seed);
    let mut next_view = 0_u64;
    let mut next_output = 1_u64;
    let mut outcomes = Vec::with_capacity(RESERVED_PROPERTY_STEPS);
    let mut stats = PropStats::default();

    for step_idx in 0..RESERVED_PROPERTY_STEPS {
        let input = next_property_input(&mut rng, &tree, &mut next_view, &mut next_output);
        let before = tree.clone();
        let placed_popups_before = count_placed_popups(&before);
        let outcome = tree.step(input.clone());
        match outcome {
            Outcome::Accepted => match &input {
                Input::Place { view, .. } => {
                    if before
                        .view(*view)
                        .is_some_and(|v| v.kind == ViewKind::Popup)
                    {
                        stats.accepted_popup_placements += 1;
                        if prop_popup_depth_and_root(&tree, *view).0 >= 2 {
                            stats.accepted_submenu_placements += 1;
                        }
                    } else if count_placed_popups(&tree) < placed_popups_before {
                        stats.parent_move_cascade_unplaces += 1;
                    }
                }
                Input::SetVisible { visible: false, .. } => {
                    if count_placed_popups(&tree) < placed_popups_before {
                        stats.parent_hide_cascade_unplaces += 1;
                    }
                }
                Input::RemoveOutput { output, .. } => {
                    for layer in [
                        Layer::Background,
                        Layer::Application,
                        Layer::Shell,
                        Layer::Overlay,
                    ] {
                        if let Some(order) = before.stacking_order(*output, layer) {
                            for &vk in order {
                                if let Some(bv) = before.view(vk)
                                    && bv.kind != ViewKind::Popup
                                    && let Some(bpl) = bv.placement
                                    && let Some(av) = tree.view(vk)
                                {
                                    match av.placement {
                                        Some(apl) if apl.rect != bpl.rect => {
                                            stats.migration_fitted += 1;
                                        }
                                        None => stats.migration_full_reserved_unplaced += 1,
                                        _ => {}
                                    }
                                }
                            }
                        }
                    }
                }
                _ => {}
            },
            Outcome::Rejected(reason) => {
                if tree != before {
                    return Err(format!(
                        "seed {seed} step {step_idx}: rejected {input:?} ({reason:?}) mutated tree"
                    ));
                }
                if reason == Rejection::IntersectsReservedArea {
                    stats.reserved_rejections += 1;
                }
                if reason == Rejection::OutsideParentBounds
                    && let Input::Place { view, rect, .. } = &input
                    && before
                        .view(*view)
                        .is_some_and(|v| v.kind == ViewKind::Popup)
                {
                    let (depth, root_key) = prop_popup_depth_and_root(&before, *view);
                    if depth >= 2
                        && let Some(parent_key) = before.parent(*view)
                        && let Some(ppl) = before.view(parent_key).and_then(|v| v.placement)
                        && let Some(rpl) = before.view(root_key).and_then(|v| v.placement)
                    {
                        let inside_root = rect.lies_inside_rect(rpl.rect);
                        let touches_parent = rect.touches_or_intersects(ppl.rect);
                        if !inside_root && touches_parent {
                            stats.submenu_bounds_rejections_root_half += 1;
                        } else if inside_root && !touches_parent {
                            stats.submenu_bounds_rejections_parent_half += 1;
                        }
                    }
                }
            }
        }
        if verify_invariants {
            check_reserved_invariants(&tree).map_err(|err| {
                format!("seed {seed} step {step_idx} after {input:?} -> {outcome:?}: {err}")
            })?;
        }
        outcomes.push(outcome);
    }
    Ok((outcomes, tree, stats))
}

#[test]
fn property_every_output_keeps_reserved_area_free_of_non_trusted_content() -> Checked {
    let mut total_steps = 0_usize;
    let mut total_stats = PropStats::default();
    let mut total_accepted = 0_usize;
    for seed in RESERVED_PROPERTY_SEEDS {
        let (outcomes, _tree, stats) = run_reserved_property(seed, true)?;
        total_steps += outcomes.len();
        total_stats.add(stats);
        total_accepted += outcomes
            .iter()
            .filter(|outcome| **outcome == Outcome::Accepted)
            .count();
    }
    assert_eq!(total_steps, 64 * RESERVED_PROPERTY_STEPS);
    assert!(
        total_stats.reserved_rejections > 0,
        "property test must exercise reserved-area rejections"
    );
    assert!(
        total_stats.accepted_popup_placements > 0,
        "property test must exercise accepted popup placements"
    );
    assert!(
        total_stats.accepted_submenu_placements > 0,
        "property test must exercise accepted submenu placements"
    );
    assert!(
        total_stats.submenu_bounds_rejections_root_half > 0,
        "property test must exercise depth >= 2 submenu root-bounds half rejections"
    );
    assert!(
        total_stats.submenu_bounds_rejections_parent_half > 0,
        "property test must exercise depth >= 2 submenu parent-touch half rejections"
    );
    assert!(
        total_stats.parent_move_cascade_unplaces > 0,
        "property test must exercise parent-move popup cascade unplaces"
    );
    assert!(
        total_stats.parent_hide_cascade_unplaces > 0,
        "property test must exercise parent-hide popup cascade unplaces"
    );
    assert!(
        total_stats.migration_fitted > 0,
        "property test must exercise migration safe-rect fitting"
    );
    assert!(
        total_stats.migration_full_reserved_unplaced > 0,
        "property test must exercise migration unplace on fully reserved outputs"
    );
    assert!(
        total_accepted > total_steps / 4,
        "too few accepted steps: {total_accepted} / {total_steps}"
    );
    Ok(())
}

#[test]
fn reserved_area_property_test_is_deterministic_across_runs() -> Checked {
    for seed in RESERVED_PROPERTY_SEEDS {
        let (outcomes_a, tree_a, stats_a) = run_reserved_property(seed, false)?;
        let (outcomes_b, tree_b, stats_b) = run_reserved_property(seed, false)?;
        assert_eq!(outcomes_a, outcomes_b, "seed {seed}");
        assert_eq!(tree_a, tree_b, "seed {seed}");
        assert_eq!(stats_a, stats_b, "seed {seed}");
    }
    Ok(())
}

#[test]
fn added_output_with_reserved_area_rejects_overlapping_placements() -> Checked {
    let mut tree = tree_with_config(
        &[OutputConfig::new(SIZE, Some(Rect::new(0, 0, 800, 24)))],
        LIMITS,
        4,
    )?;
    let out1 = OutputKey::new(1);
    let res1 = Rect::new(0, 0, 400, 20);
    accept_all(
        &mut tree,
        [add_output(out1, Size::new(400, 300), Some(res1)), app(1, 1)],
    )?;
    let before = tree.clone();
    assert_eq!(
        tree.step(place_on(
            1,
            out1,
            Layer::Application,
            Rect::new(0, 19, 100, 50)
        )),
        Outcome::Rejected(Rejection::IntersectsReservedArea)
    );
    assert_eq!(tree, before);
    assert_eq!(
        tree.step(place_on(
            1,
            out1,
            Layer::Application,
            Rect::new(0, 20, 100, 50)
        )),
        Outcome::Accepted
    );
    Ok(())
}
