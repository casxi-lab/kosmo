//! Work-count goldens, pre-measurement upper-bound formulas, and counterexamples
//! for `kosmo-calc`.
//!
//! Each of the eight plain-text scripts in `tests/scripts/work-counts/` runs at
//! 480x200 and 2400x1080 without `test-hooks`, collecting 17 counts (9
//! incremental work deltas and 8 end-of-measure store readings), checking the
//! scenario's pre-measurement formula, and comparing the resulting `.count`
//! text byte for byte against `tests/golden/<scenario>-<size>.count`.
//!
//! `write_goldens` and `redraw_goldens` are `#[ignore]` writers driven by
//! `cargo xtask golden` and `cargo xtask golden --verify`.

#![cfg(feature = "call-probes")]

mod work_scripts;

use std::collections::BTreeSet;
use std::fs;

use kosmo_sdk::kosmo_controls::State as ControlState;
use kosmo_sdk::kosmo_math_controls::MathView;
use kosmo_sdk::kosmo_math_kalyx::input_start;
use kosmo_sdk::kosmo_math_model::number_format::NumberFormat;
use kosmo_sdk::kosmo_math_model::presentation::{
    self, NodeKind, Operator, PresentationTree, ResultPart, Symbol,
};
use kosmo_sdk::kosmo_math_model::{NodeId, Origin, SlotRole, Start};
use kosmo_sdk::kosmo_platform::{
    PixelSize, PlatformCaps, PlatformEvent, PresentationOutcome, SurfaceId, SurfacePort as _,
    SurfaceRequest, SurfaceRole,
};
use kosmo_sdk::kosmo_scratchpad::Entry;
use kosmo_sdk::kosmo_testkit::pixels::PixelDigest;
use kosmo_sdk::kosmo_text::{LayoutCounts, MATH_BYTES, MONO_BYTES, SANS_BYTES};
use kosmo_sdk::kosmo_types::{BufferDesc, Fx, MonoTime, PixelFormat};
use kosmo_sdk::kosmo_ui::{
    App, Axis, Command, FontSize, GlyphCounts, JobPort, Key, LayoutTree, Message, Out, Readings,
    RenderWork, RoundEnd, SCROLL_DOWN, Scroll, Shell, SizeToken, Space, StoreClass, TOKENS, View,
};

use work_scripts::{
    Hooks, SCENARIOS, SIZES, Scenario, Session, WorkScript, golden_name, pixel_digest,
    run_scenario, run_script, scenario_by_number,
};

type Checked = Result<(), String>;

/// The directory of the checked-in `.count` work-count goldens.
const GOLDENS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden");

/// The directory in the workspace build output where `cargo xtask golden --verify`
/// writes redrawn `.count` goldens.
const REDRAWN: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../target/golden/kosmo-calc");

/// Cumulative incremental counters read from `Shell` and `Runtime`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Counters {
    render: RenderWork,
    glyphs: GlyphCounts,
    layout_visits: u64,
    math_laid_out: u64,
    text: LayoutCounts,
}

impl Counters {
    fn snapshot(session: &Session) -> Counters {
        Counters {
            render: session.shell.render_work(),
            glyphs: session.shell.glyph_counts(),
            layout_visits: session.shell.runtime().layout_visits(),
            math_laid_out: session.shell.runtime().leaf_parts(),
            text: session.shell.layout_counts(),
        }
    }

    fn delta(after: Counters, before: Counters) -> Result<Counters, String> {
        let sub = |a: u64, b: u64, label: &str| -> Result<u64, String> {
            a.checked_sub(b)
                .ok_or_else(|| format!("counter {label} decreased: {b} -> {a}"))
        };
        Ok(Counters {
            render: RenderWork {
                rects: sub(after.render.rects, before.render.rects, "rects")?,
                commands: sub(after.render.commands, before.render.commands, "commands")?,
                pixels: sub(after.render.pixels, before.render.pixels, "pixels")?,
            },
            glyphs: GlyphCounts {
                filled: sub(after.glyphs.filled, before.glyphs.filled, "glyphs_filled")?,
                evicted: sub(
                    after.glyphs.evicted,
                    before.glyphs.evicted,
                    "glyphs_evicted",
                )?,
            },
            layout_visits: sub(after.layout_visits, before.layout_visits, "layout_visits")?,
            math_laid_out: sub(after.math_laid_out, before.math_laid_out, "math_laid_out")?,
            text: LayoutCounts {
                shaped: sub(after.text.shaped, before.text.shaped, "text_shaped")?,
                broken: sub(after.text.broken, before.text.broken, "text_broken")?,
            },
        })
    }
}

fn render_work_delta(after: RenderWork, before: RenderWork) -> Result<RenderWork, String> {
    let sub = |a: u64, b: u64, label: &str| -> Result<u64, String> {
        a.checked_sub(b)
            .ok_or_else(|| format!("surface render_work.{label} decreased: {b} -> {a}"))
    };
    Ok(RenderWork {
        rects: sub(after.rects, before.rects, "rects")?,
        commands: sub(after.commands, before.commands, "commands")?,
        pixels: sub(after.pixels, before.pixels, "pixels")?,
    })
}

/// Complete 17-count golden record for one `(scenario, size)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct WorkCountRecord {
    deltas: Counters,
    stores: Readings,
}

impl WorkCountRecord {
    fn format(&self, name: &str) -> String {
        let g = self.stores.of(StoreClass::Glyphs);
        let l = self.stores.of(StoreClass::Layouts);
        let h = self.stores.of(StoreClass::History);
        let u = self.stores.of(StoreClass::Undo);
        format!(
            "# Work-count golden for {name}.\n\
             # Note: store_layouts_bytes applies to call-probes builds (MathBoxes includes MathWork).\n\
             rects={}\n\
             commands={}\n\
             pixels={}\n\
             glyphs_filled={}\n\
             glyphs_evicted={}\n\
             layout_visits={}\n\
             math_laid_out={}\n\
             text_shaped={}\n\
             text_broken={}\n\
             store_glyphs_entries={}\n\
             store_glyphs_bytes={}\n\
             store_layouts_entries={}\n\
             store_layouts_bytes={}\n\
             store_history_entries={}\n\
             store_history_bytes={}\n\
             store_undo_entries={}\n\
             store_undo_bytes={}\n",
            self.deltas.render.rects,
            self.deltas.render.commands,
            self.deltas.render.pixels,
            self.deltas.glyphs.filled,
            self.deltas.glyphs.evicted,
            self.deltas.layout_visits,
            self.deltas.math_laid_out,
            self.deltas.text.shaped,
            self.deltas.text.broken,
            g.entries,
            g.bytes,
            l.entries,
            l.bytes,
            h.entries,
            h.bytes,
            u.entries,
            u.bytes,
        )
    }
}

/// Optional perturbation injected right at `begin_measure` for counterexample tests.
#[derive(Clone, Copy, Debug)]
enum Perturbation {
    /// Disable measured-leaf reuse in `Runtime` before the measured action.
    SkipLeafReuse,
    /// Inject a `PresentationOutcome::Discarded` feedback for the open palette
    /// before the caret blink round.
    DiscardPaletteFeedback,
}

/// Measurement output and pre-measurement formula inputs collected during a run.
#[derive(Clone)]
struct Measured {
    record: WorkCountRecord,
    main_work: RenderWork,
    palette_work: Option<RenderWork>,
    palette_max_frame_pixels: u64,
    main_frames: usize,
    /// Scenario 1: outward-rounded bounding-union area of visible formula box.
    formula_union_area: Option<u64>,
    /// Scenarios 2, 3, 4: `(n_slot, d_anc, total_tree_nodes)` computed live.
    slot_bound: Option<(usize, usize, usize)>,
    /// Scenarios 2, 3, 4: presentation tree linear text after the measured edit.
    input_linear_text: Option<String>,
    /// Scenario 5: `(new_entry_count, sum_of_formula_nodes)` for `S_new = V_post - V_pre`.
    history_scroll_bound: Option<(usize, usize)>,
    /// Scenario 6: `(result_nodes, history_value_nodes)` computed live from both trees.
    result_frame_bound: Option<(usize, usize)>,
    /// Scenario 7: area of palette caret rect rounded outward and expanded by 1 px.
    palette_caret_area: Option<u64>,
    /// Scenario 7: logical size of the open command palette surface.
    palette_surface_size: Option<PixelSize>,
    /// Scenario 8: `(R_1, R_20)` readings after cycles 1 and 20.
    font_cycle_readings: Option<(Readings, Readings)>,
}

/// Computes the visible rectangle `[left, top, right, bottom]` in `Fx` units of
/// box `target` on a surface of size `(width, height)`, clipped along its
/// entire ancestor chain and to `[0, width] x [0, height]`.
fn visible_box_fx(
    tree: &LayoutTree,
    target: usize,
    (width, height): (u32, u32),
) -> Result<[i32; 4], String> {
    let boxes = tree.boxes();
    let mut chain = Vec::new();
    let mut cur = Some(target);
    while let Some(idx) = cur {
        chain.push(idx);
        cur = boxes
            .get(idx)
            .ok_or_else(|| format!("layout box index {idx} out of range"))?
            .parent;
    }
    chain.reverse();

    let surf_w = i32::try_from(width)
        .ok()
        .and_then(|w| w.checked_mul(Fx::UNITS_PER_PIXEL))
        .ok_or("surface width Fx overflow")?;
    let surf_h = i32::try_from(height)
        .ok()
        .and_then(|h| h.checked_mul(Fx::UNITS_PER_PIXEL))
        .ok_or("surface height Fx overflow")?;
    let mut visible = [0_i32, 0_i32, surf_w, surf_h];
    let mut content_x = 0_i32;
    let mut content_y = 0_i32;

    for idx in chain {
        let laid = &boxes[idx];
        let x0 = content_x
            .checked_add(laid.position.x.units())
            .ok_or("box x overflow")?;
        let y0 = content_y
            .checked_add(laid.position.y.units())
            .ok_or("box y overflow")?;
        let x1 = x0
            .checked_add(laid.size.width().units())
            .ok_or("box right overflow")?;
        let y1 = y0
            .checked_add(laid.size.height().units())
            .ok_or("box bottom overflow")?;
        visible = [
            visible[0].max(x0),
            visible[1].max(y0),
            visible[2].min(x1),
            visible[3].min(y1),
        ];
        content_x = x0
            .checked_sub(laid.scroll.x.units())
            .ok_or("content x overflow")?;
        content_y = y0
            .checked_sub(laid.scroll.y.units())
            .ok_or("content y overflow")?;
    }

    if visible[2] <= visible[0] || visible[3] <= visible[1] {
        return Err(format!("box {target} is clipped to empty: {visible:?}"));
    }
    Ok(visible)
}

/// Finds the unique box of `kind` in `tree`.
fn only_box(tree: &LayoutTree, kind: &str) -> Result<usize, String> {
    let mut found = tree
        .boxes()
        .iter()
        .enumerate()
        .filter(|(_, laid)| laid.kind.name() == kind && !laid.skipped)
        .map(|(idx, _)| idx);
    let first = found
        .next()
        .ok_or_else(|| format!("layout tree has no non-skipped `{kind}` box"))?;
    if found.next().is_some() {
        return Err(format!("layout tree has more than one `{kind}` box"));
    }
    Ok(first)
}

/// Rounds `[left, top, right, bottom]` in `Fx` units outward to whole pixels
/// clamped to `[0, width] x [0, height]`.
fn outward_pixels([l, t, r, b]: [i32; 4], (width, height): (u32, u32)) -> Result<[u32; 4], String> {
    let p = Fx::UNITS_PER_PIXEL;
    let clamp_x = |px: i32| -> u32 {
        if px <= 0 {
            0
        } else {
            u32::try_from(px).unwrap_or(width).min(width)
        }
    };
    let clamp_y = |py: i32| -> u32 {
        if py <= 0 {
            0
        } else {
            u32::try_from(py).unwrap_or(height).min(height)
        }
    };
    let left = clamp_x(l.div_euclid(p));
    let top = clamp_y(t.div_euclid(p));
    let right = clamp_x((r + p - 1).div_euclid(p));
    let bottom = clamp_y((b + p - 1).div_euclid(p));
    if right < left || bottom < top {
        return Err(format!(
            "invalid pixel rect [{left}, {top}, {right}, {bottom}]"
        ));
    }
    Ok([left, top, right, bottom])
}

fn rect_area([left, top, right, bottom]: [u32; 4]) -> u64 {
    u64::from(right - left) * u64::from(bottom - top)
}

/// Computes the surface-space corner of box `index` in `tree` (matching
/// `tests/palette.rs`).
fn corner_fx(tree: &LayoutTree, mut index: usize) -> (Fx, Fx) {
    let boxes = tree.boxes();
    let (mut x, mut y) = (0_i32, 0_i32);
    loop {
        x += boxes[index].position.x.units();
        y += boxes[index].position.y.units();
        let Some(parent) = boxes[index].parent else {
            return (Fx::from_units(x), Fx::from_units(y));
        };
        x -= boxes[parent].scroll.x.units();
        y -= boxes[parent].scroll.y.units();
        index = parent;
    }
}

/// Computes `(n_slot, d_anc, total_nodes)` for the cursor's current block in
/// `tree`: finds the outermost node whose origin is a fragment of `block`,
/// returning its subtree node count, its ancestor depth, and `tree.root().count()`.
fn cursor_slot_bound(
    tree: &PresentationTree,
    block: NodeId,
) -> Result<(usize, usize, usize), String> {
    fn search(node: &presentation::Node, block: NodeId, depth: usize) -> Option<(usize, usize)> {
        if let Origin::Fragment(fragment) = node.origin()
            && fragment.block() == block
        {
            return Some((node.count(), depth));
        }
        for child in node.children() {
            if let Some(found) = search(child, block, depth + 1) {
                return Some(found);
            }
        }
        None
    }

    let (n_slot, d_anc) = search(tree.root(), block, 0).ok_or_else(|| {
        format!(
            "no presentation node found for cursor block {block:?} in {:?}",
            tree.linear_text()
        )
    })?;
    Ok((n_slot, d_anc, tree.root().count()))
}

/// Collects the keys (first job IDs) of all visible (non-skipped) history
/// entries in `tree`.
fn visible_history_entries(tree: &LayoutTree) -> BTreeSet<u64> {
    tree.boxes()
        .iter()
        .filter(|laid| laid.kind.name() == "history-entry" && !laid.skipped)
        .map(|laid| laid.key.get())
        .collect()
}

/// Wraps `value` in `= value` just as `desktop/calc/src/history.rs::after_equals`
/// builds the history entry's value formula.
fn after_equals(value: &PresentationTree) -> Result<PresentationTree, String> {
    let equals = NodeKind::Operator(Operator::infix(Symbol::Equal));
    let equals =
        presentation::Node::new(equals, Origin::Frame).map_err(|err| format!("{err:?}"))?;
    let row = NodeKind::Row(vec![equals, value.root().clone()]);
    presentation::Node::new(row, Origin::Frame)
        .map(PresentationTree::new)
        .map_err(|err| format!("{err:?}"))
}

/// Counts the presentation nodes of result condition/assumption parts when
/// wrapped into a `ConditionList` of `Row([Badge, node])` items, matching
/// `desktop/calc/src/history.rs::value_lines`.
fn condition_list_nodes(conditions: &[ResultPart]) -> usize {
    if conditions.is_empty() {
        return 0;
    }
    let mut cond_nodes = 1usize;
    for part in conditions {
        let root = part.tree().root();
        match root.kind() {
            NodeKind::ConditionList(list) => {
                for item in list {
                    cond_nodes += 2 + item.count();
                }
            }
            _ => cond_nodes += 2 + root.count(),
        }
    }
    cond_nodes
}

/// Computes the total presentation-tree node count across all `Line::Formula`
/// lines of a history `entry` (input formula + `= value` formula + conditions
/// if any), matching `desktop/calc/src/history.rs::lines_of`.
fn entry_formula_nodes(entry: &Entry) -> Result<usize, String> {
    let start = input_start(entry.operation());
    let mut nodes = 0usize;
    if let Some(tree) = PresentationTree::of_structure(&entry.input().content(), start) {
        nodes += tree.root().count();
    }
    if let Some(item) = entry.outcome().and_then(|outcome| outcome.item())
        && let Ok(parts) = item.parts_in(NumberFormat::DEFAULT)
        && let Some((value, conditions)) = parts.split_first()
    {
        let tree = value.tree();
        if !matches!(tree.root().kind(), NodeKind::Text(_)) {
            let eq_tree = after_equals(tree)?;
            nodes += eq_tree.root().count();
        }
        nodes += condition_list_nodes(conditions);
    }
    Ok(nodes)
}

/// Computes the `(result_nodes, history_value_nodes)` bound for Scenario 6:
/// live node count of `ResultView`'s new result tree plus live node count of
/// `HistoryEntry #1`'s newly appearing `= value` formula tree.
fn result_frame_trees_bound(session: &Session) -> Result<(usize, usize), String> {
    let shown = session
        .shell
        .app()
        .shown_result()
        .ok_or("Scenario 6: no shown result after delivery")?;
    let parts = shown
        .parts_in(NumberFormat::DEFAULT)
        .map_err(|err| format!("shown result parts: {err:?}"))?;
    let result_nodes: usize = parts.iter().map(|part| part.tree().root().count()).sum();

    let latest_entry = session
        .shell
        .app()
        .scratchpad()
        .history()
        .last()
        .ok_or("Scenario 6: history empty after delivery")?;
    let item = latest_entry
        .outcome()
        .and_then(|outcome| outcome.item())
        .ok_or("Scenario 6: latest history entry has no delivered item")?;
    let entry_parts = item
        .parts_in(NumberFormat::DEFAULT)
        .map_err(|err| format!("history entry parts: {err:?}"))?;
    let (value, conditions) = entry_parts
        .split_first()
        .ok_or("Scenario 6: history entry item has no value part")?;
    let value_nodes = if matches!(value.tree().root().kind(), NodeKind::Text(_)) {
        0
    } else {
        after_equals(value.tree())?.root().count()
    };
    let history_value_nodes = value_nodes + condition_list_nodes(conditions);
    Ok((result_nodes, history_value_nodes))
}

/// Computes the expanded palette query caret pixel rectangle `[l, t, r, b]`
/// clipped to the palette surface dimensions (matching `tests/palette.rs`).
fn palette_caret_bounds(tree: &LayoutTree, size: PixelSize) -> Result<[u32; 4], String> {
    let index = only_box(tree, "text-input")?;
    let text = tree.boxes()[index]
        .text
        .as_ref()
        .ok_or("palette text-input has no laid-out text")?;
    let (x, y) = corner_fx(tree, index);
    let pad = TOKENS.space(Space::S);
    let caret_x = x
        .checked_add(pad)
        .ok_or("palette caret x overflow")?
        .units();
    let caret_y = y
        .checked_add(pad)
        .ok_or("palette caret y overflow")?
        .units();
    let width = TOKENS.size(SizeToken::FocusRingWidth).units();
    let height = TOKENS
        .line_height(FontSize::Body)
        .ok_or("missing Body line height")?
        .max(text.paragraph.height())
        .units();
    let [l, t, r, b] = outward_pixels(
        [caret_x, caret_y, caret_x + width, caret_y + height],
        (size.width(), size.height()),
    )?;
    Ok([
        l.saturating_sub(1),
        t.saturating_sub(1),
        r.saturating_add(1).min(size.width()),
        b.saturating_add(1).min(size.height()),
    ])
}

/// Runs `scenario` at `size` (optionally with a counterexample `perturbation`
/// at `begin_measure`), returning the 17 counts and live formula inputs.
fn measure_scenario(
    scenario: Scenario,
    size: (u32, u32),
    perturbation: Option<Perturbation>,
) -> Result<Measured, String> {
    struct Probe {
        scenario: Scenario,
        size: (u32, u32),
        perturbation: Option<Perturbation>,
        step4_before: Option<Counters>,
        step4_checked: bool,
        step4_error: Option<String>,
        begin_counters: Option<Counters>,
        begin_main_work: Option<RenderWork>,
        begin_palette_work: Option<(SurfaceId, RenderWork)>,
        pre_formula_rect: Option<[i32; 4]>,
        pre_history_visible: Option<BTreeSet<u64>>,
        palette_caret_area: Option<u64>,
        palette_surface_size: Option<PixelSize>,
        palette_max_frame_pixels: u64,
        main_frames: usize,
        r_1: Option<Readings>,
        r_20: Option<Readings>,
        end_record: Option<WorkCountRecord>,
        main_work_delta: Option<RenderWork>,
        palette_work_delta: Option<RenderWork>,
        formula_union_area: Option<u64>,
        slot_bound: Option<(usize, usize, usize)>,
        input_linear_text: Option<String>,
        history_scroll_bound: Option<(usize, usize)>,
        result_frame_bound: Option<(usize, usize)>,
    }

    impl Hooks for Probe {
        fn on_before_warmup_step_round(&mut self, step_1_based: usize, session: &Session) {
            if self.scenario.number == 6 && step_1_based == 4 {
                self.step4_before = Some(Counters::snapshot(session));
            }
        }

        fn on_after_warmup_step_round(
            &mut self,
            step_1_based: usize,
            session: &Session,
            _end: &RoundEnd,
        ) {
            if self.scenario.number == 6 && step_1_based == 4 {
                if !session.shell.app().has_running_job() {
                    self.step4_error =
                        Some("Scenario 6 round 4: expected has_running_job() == true".to_string());
                    return;
                }
                let Some(before) = self.step4_before else {
                    self.step4_error =
                        Some("Scenario 6 round 4: missing pre-round snapshot".into());
                    return;
                };
                let after = Counters::snapshot(session);
                match Counters::delta(after, before) {
                    Ok(d) => {
                        if d.math_laid_out != 0 || d.text.shaped != 0 || d.text.broken != 0 {
                            self.step4_error = Some(format!(
                                "Scenario 6 round 4 was not layout-steady: math_laid_out={} text_shaped={} text_broken={}",
                                d.math_laid_out, d.text.shaped, d.text.broken
                            ));
                        } else {
                            self.step4_checked = true;
                        }
                    }
                    Err(err) => self.step4_error = Some(err),
                }
            }
        }

        fn on_begin_measure(&mut self, session: &mut Session) -> Result<(), String> {
            if let Some(err) = self.step4_error.take() {
                return Err(err);
            }
            match self.scenario.number {
                1 => {
                    let tree = session
                        .shell
                        .runtime()
                        .layout(session.main)
                        .ok_or("Scenario 1: missing pre-action layout")?;
                    let idx = only_box(tree, "formula")?;
                    self.pre_formula_rect = Some(visible_box_fx(tree, idx, self.size)?);
                }
                5 => {
                    let history_len = session.shell.app().scratchpad().history().len();
                    if history_len != 32 {
                        return Err(format!(
                            "Scenario 5: expected 32 warmup history entries, got {history_len}"
                        ));
                    }
                    let highlighted = session
                        .shell
                        .app()
                        .active_menu()
                        .and_then(|m| m.open().selected_state())
                        .map(|s| s.id);
                    if highlighted != Some(SCROLL_DOWN) {
                        return Err(format!(
                            "Scenario 5: expected SCROLL_DOWN highlighted, got {highlighted:?}"
                        ));
                    }
                    let tree = session
                        .shell
                        .runtime()
                        .layout(session.main)
                        .ok_or("Scenario 5: missing pre-action layout")?;
                    self.pre_history_visible = Some(visible_history_entries(tree));
                }
                6 => {
                    if !self.step4_checked {
                        return Err(
                            "Scenario 6: round 4 layout-steady check did not run before measure"
                                .into(),
                        );
                    }
                    if !session.shell.app().has_running_job() {
                        return Err("Scenario 6: expected running job at begin_measure".into());
                    }
                }
                7 => {
                    let palette = session
                        .palette_surface()
                        .ok_or("Scenario 7: command palette surface not open")?;
                    let palette_size = session
                        .shell
                        .size(palette)
                        .ok_or("Scenario 7: missing palette surface size")?;
                    let tree = session
                        .shell
                        .runtime()
                        .layout(palette)
                        .ok_or("Scenario 7: missing palette layout tree")?;
                    let bounds = palette_caret_bounds(tree, palette_size)?;
                    self.palette_caret_area = Some(rect_area(bounds));
                    self.palette_surface_size = Some(palette_size);
                    self.begin_palette_work =
                        Some((palette, session.shell.surface_render_work(palette)));
                }
                _ => {}
            }

            if let Some(perturbation) = self.perturbation {
                match perturbation {
                    Perturbation::SkipLeafReuse => {
                        session.shell.runtime_mut().set_skip_leaf_reuse(true);
                    }
                    Perturbation::DiscardPaletteFeedback => {
                        let palette = session
                            .palette_surface()
                            .ok_or("counterexample 7: palette surface not open")?;
                        session
                            .backend
                            .inject(PlatformEvent::PresentationFeedback {
                                surface: palette,
                                commit_seq: 0,
                                outcome: PresentationOutcome::Discarded,
                            })
                            .map_err(|err| format!("inject discarded feedback: {err}"))?;
                    }
                }
            }

            self.begin_counters = Some(Counters::snapshot(session));
            self.begin_main_work = Some(session.shell.surface_render_work(session.main));
            Ok(())
        }

        fn on_measured_round(&mut self, session: &Session, end: &RoundEnd) {
            let palette = self.begin_palette_work.map(|(sid, _)| sid);
            for (surface, _, damage) in &end.output.frames {
                if *surface == session.main {
                    self.main_frames += 1;
                }
                if palette == Some(*surface) {
                    let frame_pixels: u64 = damage
                        .rects()
                        .iter()
                        .map(|r| u64::from(r.width()) * u64::from(r.height()))
                        .sum();
                    self.palette_max_frame_pixels = self.palette_max_frame_pixels.max(frame_pixels);
                }
            }
        }

        fn on_cycle_done(&mut self, cycle_1_based: usize, session: &Session) {
            if self.scenario.number == 8 {
                if cycle_1_based == 1 {
                    self.r_1 = Some(session.shell.readings());
                } else if cycle_1_based == 20 {
                    self.r_20 = Some(session.shell.readings());
                }
            }
        }

        fn on_end_measure(&mut self, session: &Session) -> Result<(), String> {
            let begin = self.begin_counters.ok_or("missing begin_counters")?;
            let after = Counters::snapshot(session);
            let deltas = Counters::delta(after, begin)?;
            let stores = session.shell.readings();
            self.end_record = Some(WorkCountRecord { deltas, stores });

            let begin_main = self.begin_main_work.ok_or("missing begin_main_work")?;
            self.main_work_delta = Some(render_work_delta(
                session.shell.surface_render_work(session.main),
                begin_main,
            )?);

            if let Some((palette, before_pal)) = self.begin_palette_work {
                self.palette_work_delta = Some(render_work_delta(
                    session.shell.surface_render_work(palette),
                    before_pal,
                )?);
            }

            match self.scenario.number {
                1 => {
                    let pre = self.pre_formula_rect.ok_or("missing pre_formula_rect")?;
                    let tree = session
                        .shell
                        .runtime()
                        .layout(session.main)
                        .ok_or("Scenario 1: missing post-action layout")?;
                    let idx = only_box(tree, "formula")?;
                    let post = visible_box_fx(tree, idx, self.size)?;
                    if pre[1] != post[1] || pre[3] != post[3] {
                        return Err(format!(
                            "Scenario 1: input line top/bottom changed across keystroke: pre={pre:?} post={post:?}"
                        ));
                    }
                    let union = [
                        pre[0].min(post[0]),
                        pre[1].min(post[1]),
                        pre[2].max(post[2]),
                        pre[3].max(post[3]),
                    ];
                    let pixels = outward_pixels(union, self.size)?;
                    self.formula_union_area = Some(rect_area(pixels));
                }
                2..=4 => {
                    let line = session.shell.app().scratchpad().line();
                    let block = line.cursor().block;
                    if self.scenario.number == 4 {
                        let role = line.slot(block).map(|slot| slot.role);
                        if role != Some(SlotRole::Value) {
                            return Err(format!(
                                "Scenario 4: expected cursor in piecewise value slot (SlotRole::Value), got {role:?}"
                            ));
                        }
                    }
                    let tree =
                        PresentationTree::of_structure(&line.snapshot().content(), Start::Input)
                            .ok_or("failed to build PresentationTree for input line")?;
                    self.input_linear_text = Some(tree.linear_text());
                    self.slot_bound = Some(cursor_slot_bound(&tree, block)?);
                }
                5 => {
                    if session.shell.app().active_menu().is_some() {
                        return Err("Scenario 5: context menu did not close after Enter".into());
                    }
                    let pre = self
                        .pre_history_visible
                        .as_ref()
                        .ok_or("missing pre_history_visible")?;
                    let tree = session
                        .shell
                        .runtime()
                        .layout(session.main)
                        .ok_or("Scenario 5: missing post-action layout")?;
                    let post = visible_history_entries(tree);
                    let newly_visible: Vec<u64> = post.difference(pre).copied().collect();
                    if newly_visible.is_empty() {
                        let hist_idx = only_box(tree, "history")?;
                        let hist_h = tree.boxes()[hist_idx].size.height().units();
                        let last_bottom = tree
                            .boxes()
                            .iter()
                            .filter(|b| b.kind.name() == "history-entry" && !b.skipped)
                            .map(|b| b.position.y.units() + b.size.height().units())
                            .max()
                            .unwrap_or(0);
                        return Err(format!(
                            "scenario 5 (history-scroll) {}x{}: S_new = V_post - V_pre is empty (visible={}, history_h_px={:.1}, last_bottom_px={:.1})",
                            self.size.0,
                            self.size.1,
                            post.len(),
                            f64::from(hist_h) / 64.0,
                            f64::from(last_bottom) / 64.0,
                        ));
                    }
                    let mut sum = 0usize;
                    for id in &newly_visible {
                        let entry = session
                            .shell
                            .app()
                            .scratchpad()
                            .history()
                            .iter()
                            .find(|e| e.id().first().get() == *id)
                            .ok_or_else(|| format!("Scenario 5: missing history entry {id}"))?;
                        sum += entry_formula_nodes(entry)?;
                    }
                    self.history_scroll_bound = Some((newly_visible.len(), sum));
                }
                6 => {
                    if session.shell.app().has_running_job() {
                        return Err("Scenario 6: job still running at end_measure".into());
                    }
                    self.result_frame_bound = Some(result_frame_trees_bound(session)?);
                }
                _ => {}
            }
            Ok(())
        }
    }

    let mut probe = Probe {
        scenario,
        size,
        perturbation,
        step4_before: None,
        step4_checked: false,
        step4_error: None,
        begin_counters: None,
        begin_main_work: None,
        begin_palette_work: None,
        pre_formula_rect: None,
        pre_history_visible: None,
        palette_caret_area: None,
        palette_surface_size: None,
        palette_max_frame_pixels: 0,
        main_frames: 0,
        r_1: None,
        r_20: None,
        end_record: None,
        main_work_delta: None,
        palette_work_delta: None,
        formula_union_area: None,
        slot_bound: None,
        input_linear_text: None,
        history_scroll_bound: None,
        result_frame_bound: None,
    };

    let _ = run_scenario(scenario, size, &mut probe)?;

    Ok(Measured {
        record: probe.end_record.ok_or("missing end_record")?,
        main_work: probe.main_work_delta.ok_or("missing main_work_delta")?,
        palette_work: probe.palette_work_delta,
        palette_max_frame_pixels: probe.palette_max_frame_pixels,
        main_frames: probe.main_frames,
        formula_union_area: probe.formula_union_area,
        slot_bound: probe.slot_bound,
        input_linear_text: probe.input_linear_text,
        history_scroll_bound: probe.history_scroll_bound,
        result_frame_bound: probe.result_frame_bound,
        palette_caret_area: probe.palette_caret_area,
        palette_surface_size: probe.palette_surface_size,
        font_cycle_readings: match (probe.r_1, probe.r_20) {
            (Some(r1), Some(r20)) => Some((r1, r20)),
            _ => None,
        },
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct StoreCounts {
    entries: usize,
    bytes: usize,
}

fn store_counts(readings: Readings) -> [(StoreClass, StoreCounts); 4] {
    StoreClass::ALL.map(|class| {
        let reading = readings.of(class);
        (
            class,
            StoreCounts {
                entries: reading.entries,
                bytes: reading.bytes,
            },
        )
    })
}

/// Checks Scenario 8 store stability: every class must be non-empty at `R_1`
/// and have identical entries and bytes at `R_20`.
fn check_store_stability(
    label: &str,
    r_1: [(StoreClass, StoreCounts); 4],
    r_20: [(StoreClass, StoreCounts); 4],
) -> Checked {
    for ((class, first), (last_class, last)) in r_1.into_iter().zip(r_20) {
        if class != last_class {
            return Err(format!(
                "{label}: mismatched store classes {class:?} vs {last_class:?}"
            ));
        }
        if first.entries == 0 {
            return Err(format!("{label}: {class:?} had 0 entries at R_1"));
        }
        if last.entries != first.entries || last.bytes != first.bytes {
            return Err(format!(
                "{label}: {class:?} drifted between R_1 ({} entries, {} bytes) and R_20 ({} entries, {} bytes)",
                first.entries, first.bytes, last.entries, last.bytes
            ));
        }
    }
    Ok(())
}

/// Checks the pre-measurement work-count formula for `scenario` against `m`.
fn check_formula(scenario: Scenario, size: (u32, u32), m: &Measured) -> Checked {
    let label = format!(
        "scenario {} ({}) {}x{}",
        scenario.number, scenario.slug, size.0, size.1
    );
    match scenario.number {
        1 => {
            let area = m
                .formula_union_area
                .ok_or_else(|| format!("{label}: missing formula_union_area"))?;
            if m.record.deltas.render != m.main_work {
                return Err(format!(
                    "{label}: unexpected auxiliary-window frames: total={:?} main={:?}",
                    m.record.deltas.render, m.main_work
                ));
            }
            if m.main_work.pixels == 0 {
                return Err(format!("{label}: expected > 0 main pixels drawn"));
            }
            if m.main_work.pixels > area {
                return Err(format!(
                    "{label}: main pixels {} exceeded visible formula union area {area}",
                    m.main_work.pixels
                ));
            }
            Ok(())
        }
        2..=4 => {
            let (n_slot, d_anc, total) = m
                .slot_bound
                .ok_or_else(|| format!("{label}: missing slot_bound"))?;
            let bound = u64::try_from(n_slot + d_anc).unwrap_or(u64::MAX);
            let actual = m.record.deltas.math_laid_out;
            if actual == 0 {
                return Err(format!("{label}: expected > 0 math_laid_out"));
            }
            if actual > bound {
                return Err(format!(
                    "{label}: math_laid_out {actual} exceeded N_slot({n_slot}) + D_anc({d_anc}) = {bound} (total tree nodes={total})"
                ));
            }
            Ok(())
        }
        5 => {
            let (new_count, bound) = m
                .history_scroll_bound
                .ok_or_else(|| format!("{label}: missing history_scroll_bound"))?;
            if new_count == 0 {
                return Err(format!(
                    "{label}: S_new = V_post - V_pre is empty; scroll step revealed no new history entry"
                ));
            }
            let bound_u64 = u64::try_from(bound).unwrap_or(u64::MAX);
            let actual = m.record.deltas.math_laid_out;
            if actual > bound_u64 {
                return Err(format!(
                    "{label}: math_laid_out {actual} exceeded S_new ({new_count} entries) formula node sum {bound_u64}"
                ));
            }
            Ok(())
        }
        6 => {
            let (result_nodes, history_nodes) = m
                .result_frame_bound
                .ok_or_else(|| format!("{label}: missing result_frame_bound"))?;
            let bound = u64::try_from(result_nodes + history_nodes).unwrap_or(u64::MAX);
            let actual = m.record.deltas.math_laid_out;
            if actual == 0 {
                return Err(format!("{label}: expected > 0 math_laid_out"));
            }
            if actual > bound {
                return Err(format!(
                    "{label}: math_laid_out {actual} exceeded ResultView({result_nodes}) + HistoryEntry#1({history_nodes}) = {bound}"
                ));
            }
            Ok(())
        }
        7 => {
            if m.main_frames != 0 || m.main_work != RenderWork::default() {
                return Err(format!(
                    "{label}: main surface drew during palette blink: frames={} work={:?}",
                    m.main_frames, m.main_work
                ));
            }
            if m.record.deltas.math_laid_out != 0
                || m.record.deltas.text.shaped != 0
                || m.record.deltas.text.broken != 0
            {
                return Err(format!(
                    "{label}: expected 0 math/text layout work during caret blink, got math={} shaped={} broken={}",
                    m.record.deltas.math_laid_out,
                    m.record.deltas.text.shaped,
                    m.record.deltas.text.broken
                ));
            }
            let caret_area = m
                .palette_caret_area
                .ok_or_else(|| format!("{label}: missing palette_caret_area"))?;
            let pal_work = m
                .palette_work
                .ok_or_else(|| format!("{label}: missing palette_work"))?;
            if pal_work.pixels == 0 {
                return Err(format!("{label}: expected > 0 palette pixels drawn"));
            }
            if pal_work.pixels > caret_area {
                return Err(format!(
                    "{label}: palette pixels {} exceeded expanded caret rect area {caret_area}",
                    pal_work.pixels
                ));
            }
            Ok(())
        }
        8 => {
            let (r_1, r_20) = m
                .font_cycle_readings
                .ok_or_else(|| format!("{label}: missing R_1 / R_20 readings"))?;
            check_store_stability(&label, store_counts(r_1), store_counts(r_20))
        }
        other => Err(format!("unknown scenario number {other}")),
    }
}

/// Parses `<slug>-<width>x<height>` back into `(Scenario, (width, height))`.
fn lookup_case(name: &str) -> Result<(Scenario, (u32, u32)), String> {
    for scenario in SCENARIOS {
        for size in SIZES {
            if golden_name(scenario, size) == name {
                return Ok((scenario, size));
            }
        }
    }
    Err(format!("unknown work-count golden {name:?}"))
}

fn file_in(dir: &str, name: &str) -> String {
    format!("{dir}/{name}.count")
}

/// Compares `actual` `.count` text byte for byte against `golden`, reporting
/// the first differing line if they do not match.
fn compare_count(name: &str, golden: &[u8], actual: &str) -> Checked {
    if golden == actual.as_bytes() {
        return Ok(());
    }
    let golden_text = String::from_utf8_lossy(golden);
    let mut old = golden_text.split_inclusive('\n');
    let mut new = actual.split_inclusive('\n');
    for line_no in 1.. {
        match (new.next(), old.next()) {
            (Some(a), Some(b)) if a == b => {}
            (a, b) => {
                let shown =
                    |line: Option<&str>| line.map_or("the end".to_string(), |s| format!("{s:?}"));
                return Err(format!(
                    "{name}: line {line_no} is {} measured and {} in the golden",
                    shown(a),
                    shown(b)
                ));
            }
        }
    }
    Ok(())
}

/// Runs the scenario and size named `name`, checks its pre-measurement formula,
/// and verifies the formatted `.count` text matches `tests/golden/<name>.count`
/// byte for byte. The goldens step of `cargo xtask check` finds referenced
/// work-count goldens by calls to this function with a string literal.
fn matches_count_golden(name: &str) -> Checked {
    let (scenario, size) = lookup_case(name)?;
    let measured = measure_scenario(scenario, size, None)?;
    check_formula(scenario, size, &measured)?;
    let actual = measured.record.format(name);
    let path = file_in(GOLDENS, name);
    let golden = fs::read(&path).map_err(|err| format!("{path}: {err}"))?;
    compare_count(name, &golden, &actual)
}

/// Writes all 16 `.count` goldens into `dir` after verifying every scenario's
/// pre-measurement formula passes.
fn write_all(dir: &str) -> Checked {
    fs::create_dir_all(dir).map_err(|err| format!("{dir}: {err}"))?;
    for scenario in SCENARIOS {
        for size in SIZES {
            let name = golden_name(scenario, size);
            let measured = measure_scenario(scenario, size, None)?;
            check_formula(scenario, size, &measured)?;
            let text = measured.record.format(&name);
            let path = file_in(dir, &name);
            fs::write(&path, text).map_err(|err| format!("{path}: {err}"))?;
        }
    }
    Ok(())
}

#[test]
fn input_key_480x200_matches_count_golden() -> Checked {
    matches_count_golden("input-key-480x200")
}

#[test]
fn input_key_2400x1080_matches_count_golden() -> Checked {
    matches_count_golden("input-key-2400x1080")
}

#[test]
fn denominator_char_480x200_matches_count_golden() -> Checked {
    matches_count_golden("denominator-char-480x200")
}

#[test]
fn denominator_char_2400x1080_matches_count_golden() -> Checked {
    matches_count_golden("denominator-char-2400x1080")
}

#[test]
fn nested_64_480x200_matches_count_golden() -> Checked {
    matches_count_golden("nested-64-480x200")
}

#[test]
fn nested_64_2400x1080_matches_count_golden() -> Checked {
    matches_count_golden("nested-64-2400x1080")
}

#[test]
fn piecewise_cell_480x200_matches_count_golden() -> Checked {
    matches_count_golden("piecewise-cell-480x200")
}

#[test]
fn piecewise_cell_2400x1080_matches_count_golden() -> Checked {
    matches_count_golden("piecewise-cell-2400x1080")
}

#[test]
fn history_scroll_480x200_matches_count_golden() -> Checked {
    matches_count_golden("history-scroll-480x200")
}

#[test]
fn history_scroll_2400x1080_matches_count_golden() -> Checked {
    matches_count_golden("history-scroll-2400x1080")
}

#[test]
fn result_appears_480x200_matches_count_golden() -> Checked {
    matches_count_golden("result-appears-480x200")
}

#[test]
fn result_appears_2400x1080_matches_count_golden() -> Checked {
    matches_count_golden("result-appears-2400x1080")
}

#[test]
fn palette_caret_blink_480x200_matches_count_golden() -> Checked {
    matches_count_golden("palette-caret-blink-480x200")
}

#[test]
fn palette_caret_blink_2400x1080_matches_count_golden() -> Checked {
    matches_count_golden("palette-caret-blink-2400x1080")
}

#[test]
fn font_tier_cycle_480x200_matches_count_golden() -> Checked {
    matches_count_golden("font-tier-cycle-480x200")
}

#[test]
fn font_tier_cycle_2400x1080_matches_count_golden() -> Checked {
    matches_count_golden("font-tier-cycle-2400x1080")
}

#[test]
#[ignore = "writes the work-count goldens; cargo xtask golden runs it and then writes MANIFEST"]
fn write_goldens() -> Checked {
    write_all(GOLDENS)
}

#[test]
#[ignore = "writes the work-count goldens again into the build directory; cargo xtask golden --verify runs it"]
fn redraw_goldens() -> Checked {
    write_all(REDRAWN)
}

#[test]
fn every_scenario_and_size_has_its_count_golden_and_no_other_file() -> Checked {
    let mut files: Vec<String> = fs::read_dir(GOLDENS)
        .map_err(|err| format!("{GOLDENS}: {err}"))?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|file| file != "MANIFEST" && !file.starts_with('.'))
        .collect();
    files.sort();
    let mut expected: Vec<String> = SCENARIOS
        .iter()
        .flat_map(|&scenario| {
            SIZES
                .iter()
                .map(move |&size| format!("{}.count", golden_name(scenario, size)))
        })
        .collect();
    expected.sort();
    assert_eq!(files, expected);
    assert_eq!(expected.len(), SCENARIOS.len() * SIZES.len());
    Ok(())
}

#[test]
fn counterexample_discarded_feedback_breaks_palette_caret_gates() -> Checked {
    let scenario = scenario_by_number(7).ok_or("missing scenario 7")?;
    for size in SIZES {
        let name = golden_name(scenario, size);
        let measured =
            measure_scenario(scenario, size, Some(Perturbation::DiscardPaletteFeedback))?;
        // Main window still draws zero frames; only the palette draws its whole frame.
        assert_eq!(
            measured.main_frames, 0,
            "{name}: main drew unexpected frame"
        );
        assert_eq!(
            measured.main_work,
            RenderWork::default(),
            "{name}: main had unexpected render work"
        );
        let pal_size = measured
            .palette_surface_size
            .ok_or_else(|| format!("{name}: missing palette_surface_size"))?;
        let pal_work = measured
            .palette_work
            .ok_or_else(|| format!("{name}: missing palette_work"))?;
        let full_palette_pixels = u64::from(pal_size.width()) * u64::from(pal_size.height());
        assert_eq!(
            measured.palette_max_frame_pixels,
            full_palette_pixels,
            "{name}: discarded feedback must redraw a full palette frame ({}x{})",
            pal_size.width(),
            pal_size.height()
        );
        assert!(
            pal_work.pixels >= full_palette_pixels,
            "{name}: cumulative palette pixels {} must include the full-surface redraw ({full_palette_pixels})",
            pal_work.pixels
        );
        let Err(formula_err) = check_formula(scenario, size, &measured) else {
            return Err(format!(
                "{name}: discarded feedback must break palette caret pixel formula"
            ));
        };
        assert!(
            formula_err.contains("exceeded expanded caret rect area"),
            "{name}: unexpected formula error: {formula_err}"
        );
        let golden_path = file_in(GOLDENS, &name);
        let golden = fs::read(&golden_path).map_err(|err| format!("{golden_path}: {err}"))?;
        let actual = measured.record.format(&name);
        assert!(
            compare_count(&name, &golden, &actual).is_err(),
            "{name}: discarded feedback must also fail the .count golden gate"
        );
    }
    Ok(())
}

#[test]
fn counterexample_skip_leaf_reuse_breaks_denominator_gates() -> Checked {
    let scenario = scenario_by_number(2).ok_or("missing scenario 2")?;
    for size in SIZES {
        let name = golden_name(scenario, size);
        let normal = measure_scenario(scenario, size, None)?;
        check_formula(scenario, size, &normal)?;
        let broken = measure_scenario(scenario, size, Some(Perturbation::SkipLeafReuse))?;

        let Err(formula_err) = check_formula(scenario, size, &broken) else {
            return Err(format!(
                "{name}: skip_leaf_reuse must break denominator math_laid_out formula"
            ));
        };
        assert!(
            formula_err.contains("exceeded N_slot"),
            "{name}: unexpected formula error: {formula_err}"
        );

        let normal_text = normal.record.format(&name);
        let broken_text = broken.record.format(&name);
        let golden_path = file_in(GOLDENS, &name);
        let golden = fs::read(&golden_path).map_err(|err| format!("{golden_path}: {err}"))?;
        assert!(
            compare_count(&name, &golden, &broken_text).is_err(),
            "{name}: skip_leaf_reuse must also fail the .count golden gate"
        );

        // Exactly one line differs between normal and counterexample `.count`: `math_laid_out`.
        let diffs: Vec<(&str, &str)> = normal_text
            .lines()
            .zip(broken_text.lines())
            .filter(|(a, b)| a != b)
            .collect();
        assert_eq!(
            normal_text.lines().count(),
            broken_text.lines().count(),
            "{name}: line count changed"
        );
        assert_eq!(
            diffs.len(),
            1,
            "{name}: expected only math_laid_out to differ, got {diffs:?}"
        );
        assert!(
            diffs[0].0.starts_with("math_laid_out=") && diffs[0].1.starts_with("math_laid_out="),
            "{name}: unexpected differing line: {:?}",
            diffs[0]
        );
        let (_, _, total_nodes) = broken
            .slot_bound
            .ok_or_else(|| format!("{name}: missing slot_bound"))?;
        let total_nodes_u64 = u64::try_from(total_nodes).map_err(|err| err.to_string())?;
        assert_eq!(
            broken.record.deltas.math_laid_out, total_nodes_u64,
            "{name}: skip_leaf_reuse must relayout the whole presentation tree ({total_nodes_u64} nodes)"
        );
        assert!(
            broken.record.deltas.math_laid_out > normal.record.deltas.math_laid_out,
            "{name}: math_laid_out did not increase: {} vs {}",
            broken.record.deltas.math_laid_out,
            normal.record.deltas.math_laid_out
        );
    }
    Ok(())
}

#[test]
fn pixel_digest_matches_kosmo_testkit_encoding() -> Checked {
    let sample = [0x11_u8, 0x22, 0x33, 0xff, 0x44, 0x55, 0x66, 0x77];
    for (format, stride) in [
        (PixelFormat::Rgba8Premul, 8_u32),
        (PixelFormat::Xrgb8888, 8_u32),
        (PixelFormat::Rgb565, 4_u32),
        (PixelFormat::Argb8888Premul, 8_u32),
    ] {
        let len = usize::try_from(stride).map_err(|err| err.to_string())?;
        let desc = BufferDesc::new(2, 1, stride, format)
            .map_err(|err| format!("invalid desc: {err:?}"))?;
        let ours = pixel_digest(desc, &sample[..len]).ok_or("missing format code")?;
        let testkit = PixelDigest::of(desc, &sample[..len])
            .ok_or("testkit missing format code")?
            .sha256();
        assert_eq!(ours, testkit, "digest mismatch for {format:?}");
    }
    Ok(())
}

#[test]
fn math_view_typeset_reports_multi_pass_and_overhang_counts() -> Checked {
    use kosmo_sdk::kosmo_backend_headless::HeadlessBackend;
    use kosmo_sdk::kosmo_platform::ResourceId;
    use kosmo_sdk::kosmo_text::{MATH_FILE, MONO_FILE, SANS_FILE};
    use kosmo_sdk::kosmo_ui::{Control, DrawContext, Kind, Node};
    use std::collections::BTreeMap;

    #[derive(Clone)]
    enum WrapPart {
        Scroll(Scroll),
        Math(MathView),
    }

    struct MathApp {
        tree: PresentationTree,
    }

    impl Control<MathApp> for WrapPart {
        type State = ControlState;

        fn kind(&self) -> Kind {
            match self {
                WrapPart::Scroll(_) => Kind::new("scroll"),
                WrapPart::Math(m) => Control::<MathApp>::kind(m),
            }
        }

        fn layout(&self, state: &ControlState) -> Node<'_> {
            match self {
                WrapPart::Scroll(s) => Node::Scroll(*s),
                WrapPart::Math(m) => Control::<MathApp>::layout(m, state),
            }
        }

        fn draw(&self, cx: &mut DrawContext<'_, ControlState>) {
            if let WrapPart::Math(m) = self {
                Control::<MathApp>::draw(m, cx);
            }
        }
    }

    #[derive(Default)]
    struct NoJobs;

    impl JobPort for NoJobs {
        type Request = ();
        type Submission = u64;
        type Rejection = ();
        type CancelAnswer = ();
        type Report = ();

        fn submit(&mut self, _: ()) -> Result<u64, ()> {
            Err(())
        }

        fn cancel(&mut self, _: &u64) {}

        fn take_reports(&mut self, _: &mut Vec<()>) -> usize {
            0
        }
    }

    impl App for MathApp {
        type Message = ();
        type Control = WrapPart;
        type Port = NoJobs;

        fn command(&self, _: &Command) -> Option<()> {
            None
        }

        fn update(&mut self, _: Message<Self>, _: &mut Out<Self>) {}

        fn view(&self) -> View<WrapPart> {
            View::new(
                Key::new(0),
                WrapPart::Scroll(Scroll::new(Axis::X, Fx::ZERO).wrapping()),
            )
            .child(View::new(
                Key::new(1),
                WrapPart::Math(MathView::new(self.tree.clone())),
            ))
            .region()
        }
    }

    let run_at_width = |tree: PresentationTree, width: u32| -> Result<u64, String> {
        let output = PixelSize::new(width, 200).ok_or("invalid size")?;
        let caps = PlatformCaps::new(vec![PixelFormat::Xrgb8888], output);
        let resources = BTreeMap::from([
            (ResourceId::new(SANS_FILE), SANS_BYTES.to_vec()),
            (ResourceId::new(MONO_FILE), MONO_BYTES.to_vec()),
            (ResourceId::new(MATH_FILE), MATH_BYTES.to_vec()),
        ]);
        let mut backend = HeadlessBackend::new(caps, resources);
        let _main = backend
            .create_surface(SurfaceRequest {
                role: SurfaceRole::Main,
                size: output,
                format: PixelFormat::Xrgb8888,
            })
            .map_err(|err| format!("{err}"))?;
        let mut shell = Shell::new(MathApp { tree }, NoJobs);
        shell
            .run_round(&mut backend, Some(MonoTime::ZERO))
            .map_err(|err| format!("{err}"))?;
        Ok(shell.runtime().leaf_parts())
    };

    // An unbreakable 20-digit number exceeds `width = 80` so `fit()` runs its
    // shrink-to-smaller second pass, and italic `f` gives non-zero overhang so
    // `typeset()` calls `fit()` again on the reduced width.
    let mut line = kosmo_sdk::kosmo_math_model::EditBuffer::new();
    line.insert_text("f+12345678901234567890")
        .map_err(|err| format!("{err:?}"))?;
    let tree = PresentationTree::of_structure(&line.snapshot().content(), Start::Input)
        .ok_or("failed to build PresentationTree")?;
    let node_count = u64::try_from(tree.root().count()).map_err(|err| err.to_string())?;

    let wide = run_at_width(tree.clone(), 800)?;
    assert_eq!(
        wide, node_count,
        "wide single-pass typeset must count exactly tree.root().count()"
    );

    let narrow = run_at_width(tree, 80)?;
    assert!(
        narrow >= 3 * node_count,
        "narrow shrink-to-smaller + overhang typeset must accumulate every fit() pass: narrow={narrow} < 3 * {node_count}"
    );
    Ok(())
}

#[test]
fn check_formula_rejects_violations_at_every_scenario_boundary() -> Checked {
    let pick = |n| scenario_by_number(n).ok_or_else(|| format!("missing scenario {n}"));
    let base = measure_scenario(pick(1)?, (480, 200), None)?;
    let size = (480, 200);

    // Scenario 1: pixels <= area, > 0, no auxiliary-window frames.
    let s1 = pick(1)?;
    let mut m1 = base.clone();
    m1.formula_union_area = Some(400);
    m1.main_work = RenderWork {
        rects: 1,
        commands: 9,
        pixels: 399,
    };
    m1.record.deltas.render = m1.main_work;
    check_formula(s1, size, &m1)?;
    m1.main_work.pixels = 400;
    m1.record.deltas.render = m1.main_work;
    check_formula(s1, size, &m1)?;
    let mut m1_over = m1.clone();
    m1_over.main_work.pixels = 401;
    m1_over.record.deltas.render = m1_over.main_work;
    assert!(check_formula(s1, size, &m1_over).is_err());
    let mut m1_zero = m1.clone();
    m1_zero.main_work.pixels = 0;
    m1_zero.record.deltas.render = m1_zero.main_work;
    assert!(check_formula(s1, size, &m1_zero).is_err());
    let mut m1_aux = m1.clone();
    m1_aux.record.deltas.render.pixels = 401;
    assert!(check_formula(s1, size, &m1_aux).is_err());

    // Scenarios 2-4: 0 < math_laid_out <= N_slot + D_anc.
    let s2 = pick(2)?;
    let mut m2 = base.clone();
    m2.slot_bound = Some((1, 2, 9));
    m2.record.deltas.math_laid_out = 2;
    check_formula(s2, size, &m2)?;
    m2.record.deltas.math_laid_out = 3;
    check_formula(s2, size, &m2)?;
    m2.record.deltas.math_laid_out = 4;
    assert!(check_formula(s2, size, &m2).is_err());
    m2.record.deltas.math_laid_out = 0;
    assert!(check_formula(s2, size, &m2).is_err());

    // Scenario 5: non-empty S_new and math_laid_out <= sum nodes(e).
    let s5 = pick(5)?;
    let mut m5 = base.clone();
    m5.history_scroll_bound = Some((1, 9));
    m5.record.deltas.math_laid_out = 8;
    check_formula(s5, size, &m5)?;
    m5.record.deltas.math_laid_out = 9;
    check_formula(s5, size, &m5)?;
    m5.record.deltas.math_laid_out = 10;
    assert!(check_formula(s5, size, &m5).is_err());
    m5.history_scroll_bound = Some((0, 0));
    m5.record.deltas.math_laid_out = 0;
    assert!(check_formula(s5, size, &m5).is_err());

    // Scenario 6: 0 < math_laid_out <= result_nodes + history_nodes.
    let s6 = pick(6)?;
    let mut m6 = base.clone();
    m6.result_frame_bound = Some((3, 5));
    m6.record.deltas.math_laid_out = 7;
    check_formula(s6, size, &m6)?;
    m6.record.deltas.math_laid_out = 8;
    check_formula(s6, size, &m6)?;
    m6.record.deltas.math_laid_out = 9;
    assert!(check_formula(s6, size, &m6).is_err());
    m6.record.deltas.math_laid_out = 0;
    assert!(check_formula(s6, size, &m6).is_err());

    // Scenario 7: 0 main work, 0 math/text layout work, 0 < palette pixels <= caret_area.
    let s7 = pick(7)?;
    let mut m7 = base.clone();
    m7.main_frames = 0;
    m7.main_work = RenderWork::default();
    m7.record.deltas.math_laid_out = 0;
    m7.record.deltas.text = LayoutCounts::default();
    m7.palette_caret_area = Some(40);
    m7.palette_work = Some(RenderWork {
        rects: 1,
        commands: 1,
        pixels: 39,
    });
    check_formula(s7, size, &m7)?;
    m7.palette_work = Some(RenderWork {
        rects: 1,
        commands: 1,
        pixels: 40,
    });
    check_formula(s7, size, &m7)?;
    let mut m7_over = m7.clone();
    m7_over.palette_work = Some(RenderWork {
        rects: 1,
        commands: 1,
        pixels: 41,
    });
    assert!(check_formula(s7, size, &m7_over).is_err());
    let mut m7_main = m7.clone();
    m7_main.main_frames = 1;
    assert!(check_formula(s7, size, &m7_main).is_err());
    let mut m7_main_work = m7.clone();
    m7_main_work.main_frames = 0;
    m7_main_work.main_work = RenderWork {
        rects: 0,
        commands: 0,
        pixels: 1,
    };
    assert!(check_formula(s7, size, &m7_main_work).is_err());
    let mut m7_pal_zero = m7.clone();
    m7_pal_zero.palette_work = Some(RenderWork::default());
    assert!(check_formula(s7, size, &m7_pal_zero).is_err());
    let mut m7_math = m7.clone();
    m7_math.record.deltas.math_laid_out = 1;
    assert!(check_formula(s7, size, &m7_math).is_err());
    let mut m7_shaped = m7.clone();
    m7_shaped.record.deltas.text.shaped = 1;
    assert!(check_formula(s7, size, &m7_shaped).is_err());
    let mut m7_broken = m7.clone();
    m7_broken.record.deltas.text.broken = 1;
    assert!(check_formula(s7, size, &m7_broken).is_err());

    // Scenario 8: all four stores non-empty at R_1 and identical in both
    // entries and bytes at R_20.
    let s8 = pick(8)?;
    let mut m8_empty = base.clone();
    m8_empty.font_cycle_readings = Some((base.record.stores, base.record.stores));
    assert!(check_formula(s8, size, &m8_empty).is_err());
    let m8_real = measure_scenario(s8, size, None)?;
    let (r1, _r20) = m8_real
        .font_cycle_readings
        .ok_or("missing R_1/R_20 from scenario 8")?;
    let mut m8_ok = base.clone();
    m8_ok.font_cycle_readings = Some((r1, r1));
    check_formula(s8, size, &m8_ok)?;
    let mut m8_drift = base.clone();
    m8_drift.font_cycle_readings = Some((r1, base.record.stores));
    assert!(check_formula(s8, size, &m8_drift).is_err());

    let counts = store_counts(r1);
    check_store_stability("s8", counts, counts)?;
    for (idx, &(class, _)) in counts.iter().enumerate() {
        let mut zero_entries = counts;
        zero_entries[idx].1.entries = 0;
        assert!(
            check_store_stability("s8", zero_entries, zero_entries).is_err(),
            "class {class:?} with 0 entries at R_1 must fail"
        );

        let mut entries_only = counts;
        entries_only[idx].1.entries += 1;
        assert!(
            check_store_stability("s8", counts, entries_only).is_err(),
            "class {class:?} with entries-only drift must fail"
        );

        let mut bytes_only = counts;
        bytes_only[idx].1.bytes += 1;
        assert!(
            check_store_stability("s8", counts, bytes_only).is_err(),
            "class {class:?} with bytes-only drift must fail"
        );
    }

    Ok(())
}

#[test]
fn live_bounds_match_expected_and_visible_box_clips_ancestor_chain() -> Checked {
    let pick = |n| scenario_by_number(n).ok_or_else(|| format!("missing scenario {n}"));
    let expected_nested = format!("{}1/12{}", "1/(".repeat(63), ")".repeat(63));
    for size in SIZES {
        let m1 = measure_scenario(pick(1)?, size, None)?;
        assert_eq!(
            m1.formula_union_area,
            Some(m1.main_work.pixels),
            "scenario 1 {}x{}: live formula_union_area must equal measured pixels",
            size.0,
            size.1
        );

        let m2 = measure_scenario(pick(2)?, size, None)?;
        let (slot, depth, total) = m2.slot_bound.ok_or("scenario 2 missing slot_bound")?;
        assert_eq!((slot, depth), (1, 2), "scenario 2 {}x{}", size.0, size.1);
        assert!(total > slot + depth);
        assert_eq!(
            m2.input_linear_text.as_deref(),
            Some("sqrt(x + 1)/23"),
            "scenario 2 {}x{} linear_text",
            size.0,
            size.1
        );

        let m3 = measure_scenario(pick(3)?, size, None)?;
        let (slot, depth, total) = m3.slot_bound.ok_or("scenario 3 missing slot_bound")?;
        assert_eq!((slot, depth), (1, 128), "scenario 3 {}x{}", size.0, size.1);
        assert!(total > slot + depth);
        assert_eq!(
            m3.input_linear_text.as_deref(),
            Some(expected_nested.as_str()),
            "scenario 3 {}x{} linear_text",
            size.0,
            size.1
        );

        let m4 = measure_scenario(pick(4)?, size, None)?;
        let (slot, depth, total) = m4.slot_bound.ok_or("scenario 4 missing slot_bound")?;
        assert_eq!((slot, depth), (4, 3), "scenario 4 {}x{}", size.0, size.1);
        assert!(total > slot + depth);
        assert_eq!(
            m4.input_linear_text.as_deref(),
            Some("piecewise(x > 0, x + 12, 1/2)"),
            "scenario 4 {}x{} linear_text",
            size.0,
            size.1
        );

        let m5 = measure_scenario(pick(5)?, size, None)?;
        assert_eq!(
            m5.history_scroll_bound,
            Some((1, 9)),
            "scenario 5 {}x{}",
            size.0,
            size.1
        );

        let m6 = measure_scenario(pick(6)?, size, None)?;
        assert_eq!(
            m6.result_frame_bound,
            Some((3, 5)),
            "scenario 6 {}x{}",
            size.0,
            size.1
        );

        let m7 = measure_scenario(pick(7)?, size, None)?;
        assert_eq!(
            m7.palette_caret_area,
            Some(88),
            "scenario 7 {}x{}: expanded caret rect area must match 4x22 = 88",
            size.0,
            size.1
        );
    }

    // Exercise genuine ancestor-chain clipping in `visible_box_fx`: at 480x200
    // an unbreakable 20-factor fraction result overflows its horizontal
    // `ScrollView` ancestor and scrolls right, so the clipped visible rectangle
    // is strictly narrower than both the unclipped result box and the surface.
    struct EmptyHooks;
    impl Hooks for EmptyHooks {}

    let numerator = (1..=20)
        .map(|i| format!("factor{i}"))
        .collect::<Vec<_>>()
        .join("*");
    let script = WorkScript::parse(&format!(
        "work-script 1\n\
         type main 1\n\
         settle\n\
         submit-value ({numerator})/7\n\
         measure\n\
         key main named:right mods=alt+shift\n\
         settle\n"
    ))?;
    let mut hooks = EmptyHooks;
    let session = run_script(&script, (480, 200), &mut hooks)?;
    let tree = session
        .shell
        .runtime()
        .layout(session.main)
        .ok_or("missing main layout tree for clipping test")?;
    let result_idx = only_box(tree, "result")?;
    let parent_idx = tree.boxes()[result_idx]
        .parent
        .ok_or("result box missing scroll ancestor")?;
    let raw_width = tree.boxes()[result_idx].size.width().units();
    let parent_width = tree.boxes()[parent_idx].size.width().units();
    let scroll_x = tree.boxes()[parent_idx].scroll.x.units();
    let surf_w = 480 * Fx::UNITS_PER_PIXEL;
    assert!(
        raw_width > surf_w,
        "test setup must overflow the 480 px surface: raw_width={raw_width} <= {surf_w}"
    );
    assert!(
        scroll_x > 0,
        "test setup must scroll the horizontal viewport: scroll_x={scroll_x}"
    );
    let vis = visible_box_fx(tree, result_idx, (480, 200))?;
    let parent_vis = visible_box_fx(tree, parent_idx, (480, 200))?;
    let vis_width = vis[2] - vis[0];
    assert!(
        vis_width > 0 && vis_width < raw_width,
        "visible_box_fx must strictly clip the unclipped box: vis_width={vis_width} raw_width={raw_width}"
    );
    assert!(
        vis_width <= parent_width && vis_width < surf_w,
        "visible_box_fx must stay within ancestor viewport and surface: vis_width={vis_width} parent_width={parent_width} surf_w={surf_w}"
    );
    assert_eq!(
        vis[0], parent_vis[0],
        "scrolled left edge must clip to ancestor left edge: vis={vis:?} parent_vis={parent_vis:?}"
    );
    assert!(
        vis[0] > 0 && vis[2] <= parent_vis[2] && vis[2] < surf_w,
        "visible_box_fx must respect ancestor padding and right clip: vis={vis:?} parent_vis={parent_vis:?}"
    );

    // Exercise vertical scroll-offset sensitivity in `visible_box_fx`: after
    // Scenario 5 scrolls `history` down by 16 px at 480x200, the top entry's
    // clipped height must drop by exactly `scroll_y`.
    let mut s5_hooks = EmptyHooks;
    let s5_session = run_scenario(pick(5)?, (480, 200), &mut s5_hooks)?;
    let s5_tree = s5_session
        .shell
        .runtime()
        .layout(s5_session.main)
        .ok_or("missing main layout tree for scenario 5 scroll-offset check")?;
    let hist_idx = only_box(s5_tree, "history")?;
    let scroll_y = s5_tree.boxes()[hist_idx].scroll.y.units();
    assert_eq!(
        scroll_y,
        16 * Fx::UNITS_PER_PIXEL,
        "scenario 5 480x200 must scroll history down by 16 px"
    );
    let top_entry_idx = s5_tree
        .boxes()
        .iter()
        .enumerate()
        .find(|(_, laid)| {
            laid.kind.name() == "history-entry"
                && !laid.skipped
                && laid.parent == Some(hist_idx)
                && laid.position.y.units() == 0
        })
        .map(|(idx, _)| idx)
        .ok_or("missing top history-entry at y=0 after 16 px scroll")?;
    let raw_entry_h = s5_tree.boxes()[top_entry_idx].size.height().units();
    assert!(
        raw_entry_h > scroll_y,
        "top history-entry height {raw_entry_h} must exceed scroll_y {scroll_y}"
    );
    let entry_vis = visible_box_fx(s5_tree, top_entry_idx, (480, 200))?;
    assert_eq!(
        entry_vis[3] - entry_vis[1],
        raw_entry_h - scroll_y,
        "visible_box_fx must subtract ancestor scroll.y from vertical span"
    );

    // Exercise horizontal scroll-offset sensitivity in `visible_box_fx`: a
    // 40 px tile at x=0 inside a Row inside a horizontal Scroll offset by
    // 16 px must clip to exactly 24 px wide.
    {
        use kosmo_sdk::kosmo_backend_headless::HeadlessBackend;
        use kosmo_sdk::kosmo_platform::ResourceId;
        use kosmo_sdk::kosmo_text::{MATH_FILE, MONO_FILE, SANS_FILE};
        use kosmo_sdk::kosmo_types::Size;
        use kosmo_sdk::kosmo_ui::{Control, DrawContext, Kind, Node, Row};
        use std::collections::BTreeMap;

        #[derive(Clone, Copy)]
        enum StripPart {
            Scroll(Scroll),
            Row,
            Tile(&'static str, i32),
        }

        struct StripApp;

        impl Control<StripApp> for StripPart {
            type State = ControlState;

            fn kind(&self) -> Kind {
                match self {
                    StripPart::Scroll(_) => Kind::new("scroll"),
                    StripPart::Row => Kind::new("row"),
                    StripPart::Tile(name, _) => Kind::new(name),
                }
            }

            fn layout(&self, _: &ControlState) -> Node<'_> {
                match *self {
                    StripPart::Scroll(s) => Node::Scroll(s),
                    StripPart::Row => Node::Row(Row::new()),
                    StripPart::Tile(_, w) => Node::Fixed(
                        Size::new(
                            Fx::from_units(w * Fx::UNITS_PER_PIXEL),
                            Fx::from_units(20 * Fx::UNITS_PER_PIXEL),
                        )
                        .unwrap_or_default(),
                    ),
                }
            }

            fn draw(&self, _: &mut DrawContext<'_, ControlState>) {}
        }

        #[derive(Default)]
        struct NoStripJobs;

        impl JobPort for NoStripJobs {
            type Request = ();
            type Submission = u64;
            type Rejection = ();
            type CancelAnswer = ();
            type Report = ();

            fn submit(&mut self, _: ()) -> Result<u64, ()> {
                Err(())
            }

            fn cancel(&mut self, _: &u64) {}

            fn take_reports(&mut self, _: &mut Vec<()>) -> usize {
                0
            }
        }

        impl App for StripApp {
            type Message = ();
            type Control = StripPart;
            type Port = NoStripJobs;

            fn command(&self, _: &Command) -> Option<()> {
                None
            }

            fn update(&mut self, _: Message<Self>, _: &mut Out<Self>) {}

            fn view(&self) -> View<StripPart> {
                View::new(
                    Key::new(0),
                    StripPart::Scroll(Scroll::new(
                        Axis::X,
                        Fx::from_units(16 * Fx::UNITS_PER_PIXEL),
                    )),
                )
                .child(
                    View::new(Key::new(1), StripPart::Row)
                        .child(View::new(Key::new(2), StripPart::Tile("left-tile", 40)))
                        .child(View::new(Key::new(3), StripPart::Tile("right-tile", 300))),
                )
                .region()
            }
        }

        let output = PixelSize::new(200, 100).ok_or("invalid strip size")?;
        let caps = PlatformCaps::new(vec![PixelFormat::Xrgb8888], output);
        let resources = BTreeMap::from([
            (ResourceId::new(SANS_FILE), SANS_BYTES.to_vec()),
            (ResourceId::new(MONO_FILE), MONO_BYTES.to_vec()),
            (ResourceId::new(MATH_FILE), MATH_BYTES.to_vec()),
        ]);
        let mut backend = HeadlessBackend::new(caps, resources);
        let surf = backend
            .create_surface(SurfaceRequest {
                role: SurfaceRole::Main,
                size: output,
                format: PixelFormat::Xrgb8888,
            })
            .map_err(|err| format!("{err}"))?;
        let mut shell = Shell::new(StripApp, NoStripJobs);
        shell
            .run_round(&mut backend, Some(MonoTime::ZERO))
            .map_err(|err| format!("{err}"))?;
        let strip_tree = shell
            .runtime()
            .layout(surf)
            .ok_or("missing strip layout tree")?;
        let left_idx = only_box(strip_tree, "left-tile")?;
        let left_vis = visible_box_fx(strip_tree, left_idx, (200, 100))?;
        assert_eq!(
            left_vis[2] - left_vis[0],
            24 * Fx::UNITS_PER_PIXEL,
            "visible_box_fx must subtract ancestor scroll.x from horizontal span: {left_vis:?}"
        );
    }

    Ok(())
}
