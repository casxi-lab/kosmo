//! Property tests for grid, flex and fixed-height containers mixed with rows,
//! columns, scroll containers, scroll lists, text leaves, measured leaves and
//! fixed-size leaves across all four font tiers from a fixed SplitMix64 seed.

use std::panic::{AssertUnwindSafe, catch_unwind};

use kosmo_text::FontSet;
use kosmo_types::{Fx, Size};

use super::random::{check_list, check_skipped, list};
use super::{Layouts, Part, Slips, Spec, build, changed_slip, fonts, random_slip, rebuild};
use crate::hit::LayoutError;
use crate::layout::{
    Align, Axis, Column, Constraint, FixedHeight, Font, Grid, HeightSpec, LayoutTree,
    MAX_GRID_COLUMNS, MAX_LAYOUT_INPUT, Overflow, Row, RowAlign, TreeBox, layout, relayout,
};
use crate::random::SplitMix64;
use crate::tokens::{
    Appearance, ColorToken, ContrastMode, FontSize, FontTier, SizeToken, Space, Tokens,
};
use crate::tree::{Tree, WidgetId};

/// The seed of the first group; group `n` uses `SEED + n`.
const SEED: u64 = 0x6b6f_736d_6f02_0301;

/// The number of random container groups.
const GROUPS: u64 = 1_000;

/// One group in this many injects an out-of-range input.
const OUT_OF_RANGE_EVERY: u64 = 16;

/// The most nodes of a tree.
const MAX_NODES: usize = 48;

/// The greatest depth of a tree, the root counted as 1.
const MAX_DEPTH: usize = 12;

/// The most text leaves of a tree.
const MAX_TEXTS: usize = 8;

/// The most characters of a text leaf.
const MAX_CHARACTERS: usize = 20;

/// Incremental relayout mutations per in-range group.
const CHANGES: usize = 2;

struct Draft {
    part: Part,
    depth: usize,
    children: Vec<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Beyond {
    RootSide,
    MinAboveMax,
    LeafSide,
    Request,
    GridInvalid,
    FixedHeightTooTall,
}

fn tokens_for_group(number: u64) -> Tokens {
    let tier = FontTier::ALL[(number % FontTier::ALL.len() as u64) as usize];
    let contrast = if (number / 4).is_multiple_of(2) {
        ContrastMode::Standard
    } else {
        ContrastMode::HighContrast
    };
    Tokens::for_appearance(Appearance::new(contrast, tier))
}

fn side(rng: &mut SplitMix64) -> Fx {
    let limit = MAX_LAYOUT_INPUT.units();
    Fx::from_units(match rng.below(5) {
        0 => 0,
        1 => 1,
        2 => rng.below(128 * 64 + 1) as i32,
        3 => rng.below(1024 * 64 + 1) as i32,
        _ => limit,
    })
}

fn request(rng: &mut SplitMix64) -> Fx {
    let limit = MAX_LAYOUT_INPUT.units();
    Fx::from_units(match rng.below(4) {
        0 => 0,
        1 => -limit,
        2 => limit,
        _ => rng.below(2 * limit as usize + 1) as i32 - limit,
    })
}

fn space(rng: &mut SplitMix64) -> Option<Space> {
    [
        None,
        Some(Space::Xs),
        Some(Space::S),
        Some(Space::M),
        Some(Space::L),
    ][rng.below(5)]
}

fn font_size(rng: &mut SplitMix64) -> FontSize {
    [FontSize::Small, FontSize::Body, FontSize::Large][rng.below(3)]
}

fn size_token(rng: &mut SplitMix64) -> SizeToken {
    [
        SizeToken::BorderWidth,
        SizeToken::FocusRingWidth,
        SizeToken::SeparatorThickness,
        SizeToken::ProgressHeight,
        SizeToken::CornerRadius,
    ][rng.below(5)]
}

fn fragment(rng: &mut SplitMix64) -> String {
    const CHARS: &[u8] = b"0123456789+-*/= abcdefxyz\n";
    let len = rng.below(MAX_CHARACTERS + 1);
    (0..len)
        .map(|_| CHARS[rng.below(CHARS.len())] as char)
        .collect()
}

fn random_grid(rng: &mut SplitMix64) -> Grid {
    let cols = 1 + rng.below(MAX_GRID_COLUMNS);
    let mut weights = Vec::with_capacity(cols);
    for _ in 0..cols {
        weights.push((1 + rng.below(6)) as u16);
    }
    let mut grid =
        Grid::weighted(&weights).align([Align::Start, Align::Center, Align::End][rng.below(3)]);
    if let Some(gap) = space(rng) {
        grid = grid.col_gap(gap);
    }
    if let Some(gap) = space(rng) {
        grid = grid.row_gap(gap);
    }
    if let Some(pad) = space(rng) {
        grid = grid.padding(pad);
    }
    if rng.below(2) == 0 {
        grid = grid.painted();
    }
    grid
}

fn random_flex(rng: &mut SplitMix64) -> Part {
    let axis = [Axis::X, Axis::Y][rng.below(2)];
    let count = rng.below(6);
    let mut weights = Vec::with_capacity(count);
    for _ in 0..count {
        weights.push(if rng.below(2) == 0 {
            0
        } else {
            (1 + rng.below(4)) as u16
        });
    }
    // None, one, or more, of which some name the same child or none.
    let limits = [0, 0, 1, 2, 3][rng.below(5)];
    let limits: Vec<_> = (0..limits)
        .map(|_| (rng.below(4), random_fixed_height(rng).spec()))
        .collect();
    let named = limits.iter().map(|&(child, _)| child);
    let whole = named.filter(|_| rng.below(3) == 0).collect();
    Part::Flex {
        axis,
        weights,
        limits,
        whole,
        spacing: space(rng),
        padding: space(rng),
        align: [Align::Start, Align::Center, Align::End][rng.below(3)],
        painted: count % 2 == 1,
    }
}

fn random_fixed_height(rng: &mut SplitMix64) -> FixedHeight {
    if rng.below(2) == 0 {
        FixedHeight::lines(font_size(rng), rng.below(10) as u16)
    } else {
        FixedHeight::token(size_token(rng))
    }
}

fn part(rng: &mut SplitMix64, texts: &mut usize) -> Part {
    match rng.below(100) {
        0..15 => Part::Grid(random_grid(rng)),
        15..30 => random_flex(rng),
        30..42 => Part::FixedHeight(random_fixed_height(rng)),
        42..52 => {
            let align = [
                RowAlign::Start,
                RowAlign::Center,
                RowAlign::End,
                RowAlign::Baseline,
            ][rng.below(4)];
            let mut row = Row::new().align(align);
            if let Some(s) = space(rng) {
                row = row.spacing(s);
            }
            if let Some(p) = space(rng) {
                row = row.padding(p);
            }
            Part::Row(row)
        }
        52..62 => {
            let align = [Align::Start, Align::Center, Align::End][rng.below(3)];
            let mut col = Column::new().align(align);
            if let Some(s) = space(rng) {
                col = col.spacing(s);
            }
            if let Some(p) = space(rng) {
                col = col.padding(p);
            }
            Part::Column(col)
        }
        62..72 => Part::Scroll([Axis::X, Axis::Y][rng.below(2)], request(rng)),
        72..86 if *texts < MAX_TEXTS => {
            *texts += 1;
            let font = [Font::Sans, Font::Mono][rng.below(2)];
            Part::Text(fragment(rng), font, font_size(rng), ColorToken::Text)
        }
        86..93 => Part::Measured(random_slip(rng)),
        93..97 => Part::List(list(rng)),
        _ => Part::Fixed(Size::new(side(rng), side(rng)).unwrap()),
    }
}

fn tree(rng: &mut SplitMix64) -> Vec<Draft> {
    let count = 1 + rng.below(MAX_NODES);
    let mut texts = 0;
    let mut drafts = vec![Draft {
        part: part(rng, &mut texts),
        depth: 1,
        children: Vec::new(),
    }];
    for _ in 1..count {
        let open: Vec<usize> = (0..drafts.len())
            .filter(|&index| {
                let draft = &drafts[index];
                draft.depth < MAX_DEPTH
                    && match draft.part {
                        Part::Row(_)
                        | Part::Column(_)
                        | Part::Grid(_)
                        | Part::Flex { .. }
                        | Part::List(_) => true,
                        Part::Scroll(..) | Part::FixedHeight(_) => draft.children.is_empty(),
                        Part::Text(..) | Part::Fixed(_) | Part::Measured(_) => false,
                    }
            })
            .collect();
        if open.is_empty() {
            break;
        }
        let parent = open[rng.below(open.len())];
        let depth = drafts[parent].depth + 1;
        let index = drafts.len();
        drafts.push(Draft {
            part: part(rng, &mut texts),
            depth,
            children: Vec::new(),
        });
        drafts[parent].children.push(index);
    }
    drafts
}

fn root(rng: &mut SplitMix64) -> Constraint {
    let mut axis = || {
        let (min, max) = match rng.below(5) {
            0 => {
                let value = side(rng);
                (value, value)
            }
            1 => (Fx::ZERO, Fx::ZERO),
            2 => (side(rng), MAX_LAYOUT_INPUT),
            3 => (Fx::ZERO, side(rng)),
            _ => (side(rng), side(rng)),
        };
        (min.min(max), max.max(min))
    };
    let (min_w, max_w) = axis();
    let (min_h, max_h) = axis();
    Constraint::new(
        Size::new(min_w, min_h).unwrap(),
        Size::new(max_w, max_h).unwrap(),
    )
}

/// The indices of the drafts that are in no scroll list, so that they are laid
/// out.
fn outside_lists(drafts: &[Draft]) -> Vec<usize> {
    let mut outside = Vec::new();
    let mut next = vec![0];
    while let Some(index) = next.pop() {
        outside.push(index);
        if !matches!(drafts[index].part, Part::List(_)) {
            next.extend(&drafts[index].children);
        }
    }
    outside.sort_unstable();
    outside
}

fn beyond(rng: &mut SplitMix64, drafts: &mut [Draft], constraint: &mut Constraint) -> Beyond {
    let past = Fx::from_units(MAX_LAYOUT_INPUT.units() + 1);
    let wanted = rng.below(6);
    if wanted == 2 {
        let leaves: Vec<usize> = outside_lists(drafts)
            .into_iter()
            .filter(|&i| matches!(drafts[i].part, Part::Fixed(_)))
            .collect();
        if !leaves.is_empty() {
            let idx = leaves[rng.below(leaves.len())];
            if let Part::Fixed(size) = &mut drafts[idx].part {
                *size = if rng.below(2) == 0 {
                    Size::new(past, size.height()).unwrap()
                } else {
                    Size::new(size.width(), past).unwrap()
                };
            }
            return Beyond::LeafSide;
        }
    }
    if wanted == 3 {
        let scrolls: Vec<usize> = outside_lists(drafts)
            .into_iter()
            .filter(|&i| matches!(drafts[i].part, Part::Scroll(..)))
            .collect();
        if !scrolls.is_empty() {
            let idx = scrolls[rng.below(scrolls.len())];
            if let Part::Scroll(_, req) = &mut drafts[idx].part {
                *req = if rng.below(2) == 0 {
                    past
                } else {
                    Fx::from_units(-past.units())
                };
            }
            return Beyond::Request;
        }
    }
    if wanted == 4 {
        let grids: Vec<usize> = outside_lists(drafts)
            .into_iter()
            .filter(|&i| matches!(drafts[i].part, Part::Grid(_)))
            .collect();
        if !grids.is_empty() {
            let idx = grids[rng.below(grids.len())];
            drafts[idx].part = if rng.below(2) == 0 {
                Part::Grid(Grid::columns(0))
            } else {
                Part::Grid(Grid::weighted(&[1, 0]))
            };
            return Beyond::GridInvalid;
        }
    }
    if wanted == 5 {
        let fixeds: Vec<usize> = outside_lists(drafts)
            .into_iter()
            .filter(|&i| matches!(drafts[i].part, Part::FixedHeight(_)))
            .collect();
        if !fixeds.is_empty() {
            let idx = fixeds[rng.below(fixeds.len())];
            drafts[idx].part = Part::FixedHeight(FixedHeight::lines(FontSize::Large, 30_000));
            return Beyond::FixedHeightTooTall;
        }
    }
    let (min, max) = (constraint.min, constraint.max);
    if wanted == 1 {
        let top = Fx::from_units(rng.below(MAX_LAYOUT_INPUT.units() as usize) as i32);
        let above = Fx::from_units(top.units() + 1);
        *constraint = if rng.below(2) == 0 {
            Constraint::new(
                Size::new(above, min.height()).unwrap(),
                Size::new(top, max.height()).unwrap(),
            )
        } else {
            Constraint::new(
                Size::new(min.width(), above).unwrap(),
                Size::new(max.width(), top).unwrap(),
            )
        };
        return Beyond::MinAboveMax;
    }
    constraint.max = if rng.below(2) == 0 {
        Size::new(past, max.height()).unwrap()
    } else {
        Size::new(max.width(), past).unwrap()
    };
    Beyond::RootSide
}

fn spec(drafts: &[Draft], index: usize) -> Spec {
    let draft = &drafts[index];
    Spec {
        part: draft.part.clone(),
        children: draft.children.iter().map(|&c| spec(drafts, c)).collect(),
    }
}

fn preorder<'s>(spec: &'s Spec, out: &mut Vec<&'s Part>) {
    out.push(&spec.part);
    for child in &spec.children {
        preorder(child, out);
    }
}

fn attempt(
    spec: &Spec,
    constraint: Constraint,
    tokens: &Tokens,
    fonts: &mut FontSet,
) -> Result<Result<LayoutTree, LayoutError>, String> {
    let tree = build(spec);
    catch_unwind(AssertUnwindSafe(|| {
        layout(&tree, constraint, tokens, fonts)
    }))
    .map_err(|_| "the layout panicked".to_string())
}

fn oriented(x: Fx, y: Fx, axis: Axis) -> (i64, i64) {
    let (x, y) = (i64::from(x.units()), i64::from(y.units()));
    match axis {
        Axis::X => (x, y),
        Axis::Y => (y, x),
    }
}

fn lengths(size: Size, axis: Axis) -> (i64, i64) {
    oriented(size.width(), size.height(), axis)
}

fn expected_overflow(natural: (i64, i64), constraint: Constraint) -> Overflow {
    Overflow {
        x: natural.0 > i64::from(constraint.max.width().units()),
        y: natural.1 > i64::from(constraint.max.height().units()),
    }
}

fn check(tree: &LayoutTree, parts: &[&Part], tokens: &Tokens) -> Result<(), String> {
    let boxes = tree.boxes();
    if boxes.len() != parts.len() {
        return Err(format!("{} boxes for {} nodes", boxes.len(), parts.len()));
    }
    let mut children: Vec<Vec<&TreeBox>> = vec![Vec::new(); boxes.len()];
    for laid in boxes {
        if let Some(parent) = laid.parent {
            children[parent].push(laid);
        }
    }
    for (index, (laid, part)) in boxes.iter().zip(parts).enumerate() {
        let (constraint, size) = (laid.constraint, laid.size);
        let within = constraint.min.width() <= size.width()
            && size.width() <= constraint.max.width()
            && constraint.min.height() <= size.height()
            && size.height() <= constraint.max.height();
        if !within {
            return Err(format!("box {index} is outside its constraint"));
        }
        let kids = &children[index];
        if check_skipped(laid, kids, part).map_err(|why| format!("box {index}: {why}"))? {
            continue;
        }
        let checked = match part {
            Part::Row(row) => check_lane(
                laid,
                kids,
                Axis::X,
                row.spacing,
                row.padding,
                row.align == RowAlign::Baseline,
                tokens,
            ),
            Part::Column(col) => {
                check_lane(laid, kids, Axis::Y, col.spacing, col.padding, false, tokens)
            }
            Part::Flex { .. } => check_flex(laid, kids, part, tokens),
            Part::Grid(grid) => check_grid(laid, kids, *grid, tokens),
            Part::FixedHeight(fixed) => check_fixed_height(laid, kids, *fixed, tokens),
            Part::Scroll(axis, request) => check_scroll(laid, kids, *axis, *request),
            Part::List(list) => check_list(laid, kids, list, tokens),
            Part::Fixed(natural) => {
                let natural = lengths(*natural, Axis::X);
                (laid.overflow == expected_overflow(natural, constraint))
                    .then_some(())
                    .ok_or_else(|| "wrong overflow".to_string())
            }
            Part::Text(..) => match &laid.text {
                Some(text) => {
                    let p = &text.paragraph;
                    let natural = oriented(p.width(), p.height(), Axis::X);
                    (laid.overflow == expected_overflow(natural, constraint))
                        .then_some(())
                        .ok_or_else(|| "wrong overflow".to_string())
                }
                None => Err("no paragraph".to_string()),
            },
            Part::Measured(slip) => slip.natural(laid, tokens).and_then(|natural| {
                let natural = lengths(natural, Axis::X);
                (laid.overflow == expected_overflow(natural, constraint))
                    .then_some(())
                    .ok_or_else(|| "wrong overflow".to_string())
            }),
        };
        checked.map_err(|why| format!("box {index}: {why}"))?;
    }
    Ok(())
}

fn check_lane(
    laid: &TreeBox,
    kids: &[&TreeBox],
    axis: Axis,
    spacing: Option<Space>,
    padding: Option<Space>,
    by_baseline: bool,
    tokens: &Tokens,
) -> Result<(), String> {
    let units = |s: Option<Space>| s.map_or(0, |s| i64::from(tokens.space(s).units()));
    let (spacing, padding) = (units(spacing), units(padding));
    let mut along = 2 * padding;
    for (number, kid) in kids.iter().enumerate() {
        along += lengths(kid.size, axis).0 + if number > 0 { spacing } else { 0 };
    }
    let content = if by_baseline {
        let (mut above, mut below) = (0, 0);
        for kid in kids {
            let height = lengths(kid.size, axis).1;
            let baseline = kid.baseline.map_or(height, |b| i64::from(b.units()));
            above = above.max(baseline);
            below = below.max(height - baseline);
        }
        above + below
    } else {
        kids.iter()
            .map(|kid| lengths(kid.size, axis).1)
            .max()
            .unwrap_or(0)
    };
    let across = content + 2 * padding;
    let natural = match axis {
        Axis::X => (along, across),
        Axis::Y => (across, along),
    };
    let overflow = expected_overflow(natural, laid.constraint);
    if laid.overflow != overflow {
        return Err(format!(
            "wrong overflow {:?} != {overflow:?}",
            laid.overflow
        ));
    }
    let size = lengths(laid.size, Axis::X);
    let limit = (
        if overflow.x { natural.0 } else { size.0 } - padding,
        if overflow.y { natural.1 } else { size.1 } - padding,
    );
    for kid in kids {
        let (x, y) = oriented(kid.position.x, kid.position.y, Axis::X);
        let (w, h) = lengths(kid.size, Axis::X);
        if x < padding || y < padding || x + w > limit.0 || y + h > limit.1 {
            return Err(format!(
                "child ({x},{y},{w},{h}) outside content ({padding},{padding})..{limit:?}"
            ));
        }
    }
    Ok(())
}

fn check_flex(
    laid: &TreeBox,
    kids: &[&TreeBox],
    part: &Part,
    tokens: &Tokens,
) -> Result<(), String> {
    let &Part::Flex {
        axis,
        ref weights,
        spacing,
        padding,
        painted,
        ..
    } = part
    else {
        return Err("not a flex container".to_string());
    };
    if laid.draws != painted {
        return Err("a flex container draws only when it is painted".to_string());
    }
    let shown: Vec<&TreeBox> = kids.iter().copied().filter(|kid| !kid.skipped).collect();
    check_lane(laid, &shown, axis, spacing, padding, false, tokens)?;
    let units = |s: Option<Space>| s.map_or(0, |s| i64::from(tokens.space(s).units()));
    let (spacing, padding) = (units(spacing), units(padding));
    let mut fixed_used: i64 = 0;
    let mut flex_used: i64 = 0;
    let mut has_flex = false;
    for (i, kid) in kids.iter().enumerate() {
        let w = weights.get(i).copied().unwrap_or(0);
        let main_len = lengths(kid.size, axis).0;
        if w == 0 {
            fixed_used += main_len;
        } else {
            has_flex = true;
            flex_used += main_len;
        }
    }
    if has_flex {
        // A weighted child is always there.
        let gaps = |count: usize| spacing * (count as i64 - 1);
        let max_main = lengths(laid.constraint.max, axis).0;
        let remaining = (max_main - 2 * padding - gaps(shown.len()) - fixed_used).max(0);
        if flex_used > remaining {
            return Err(format!(
                "flex children sum {flex_used} exceeds remaining {remaining}"
            ));
        }
        let room = max_main - 2 * padding - gaps(kids.len());
        check_limits(laid, kids, part, room, tokens)?;
    } else if shown.len() < kids.len() {
        return Err("a child is not shown and no other has a weight".to_string());
    }
    Ok(())
}

/// Checks what the limited children of the flex container `part` were given
/// when all fixed children together have the length `room`, with the spacing beside
/// every child.
fn check_limits(
    laid: &TreeBox,
    kids: &[&TreeBox],
    part: &Part,
    room: i64,
    tokens: &Tokens,
) -> Result<(), String> {
    let &Part::Flex {
        axis,
        ref weights,
        ref limits,
        ref whole,
        spacing,
        padding,
        ..
    } = part
    else {
        return Err("not a flex container".to_string());
    };
    let units = |s: Option<Space>| s.map_or(0, |s| i64::from(tokens.space(s).units()));
    let (spacing, padding) = (units(spacing), units(padding));
    let lane = (lengths(laid.constraint.max, axis).1 - 2 * padding).max(0);
    let is_fixed = |child: usize| weights.get(child).copied().unwrap_or(0) == 0;
    let length = |child: usize| lengths(kids[child].size, axis).0;
    // Each limited child once, in the order of the limits.
    let mut limited: Vec<(usize, HeightSpec)> = Vec::new();
    for &(child, rest) in limits {
        let is_first = limited.iter().all(|&(before, _)| before != child);
        if child < kids.len() && is_fixed(child) && is_first {
            limited.push((child, rest));
        }
    }
    let others = (0..kids.len())
        .filter(|&child| is_fixed(child) && limited.iter().all(|&(named, _)| named != child));
    let mut room = room - others.map(length).sum::<i64>();
    for (child, rest) in limited {
        let left = room - height_of(rest, tokens);
        let is_whole = whole.contains(&child);
        if kids[child].skipped {
            if !is_whole {
                return Err(format!("{child} has a limit and is not shown"));
            }
            room += spacing;
            continue;
        }
        if is_whole && length(child) > left {
            return Err(format!("{child} is shown and leaves less than its limit"));
        }
        let most = if is_whole {
            i64::from(MAX_LAYOUT_INPUT.units())
        } else {
            left.max(room / 2).max(0)
        };
        let (given, across) = lengths(kids[child].constraint.max, axis);
        if given != most {
            return Err(format!("the limit of {child} is {given} and not {most}"));
        }
        if across != lane {
            return Err(format!(
                "the limited child gets {across} across, not {lane}"
            ));
        }
        room -= length(child);
    }
    Ok(())
}

fn check_grid(
    laid: &TreeBox,
    kids: &[&TreeBox],
    grid: Grid,
    tokens: &Tokens,
) -> Result<(), String> {
    if laid.draws != grid.painted {
        return Err("a grid draws only when it is painted".to_string());
    }
    let cols = usize::from(grid.column_count());
    let weights = grid.column_weights();
    let units = |s: Option<Space>| s.map_or(0, |s| i64::from(tokens.space(s).units()));
    let padding = units(grid.padding);
    let col_gap = units(grid.col_gap);
    let row_gap = units(grid.row_gap);
    if kids.is_empty() {
        let natural = (2 * padding, 2 * padding);
        if laid.overflow != expected_overflow(natural, laid.constraint) {
            return Err("empty grid overflow mismatch".to_string());
        }
        return Ok(());
    }
    let total_col_gaps = col_gap * (cols as i64 - 1);
    let avail =
        (i64::from(laid.constraint.max.width().units()) - 2 * padding - total_col_gaps).max(0);
    let weight_sum: i64 = weights.iter().map(|&w| i64::from(w)).sum();
    let mut track_w = vec![0_i64; cols];
    let mut dist = 0_i64;
    for c in 0..cols {
        track_w[c] = (avail * i64::from(weights[c])) / weight_sum;
        dist += track_w[c];
    }
    for item in track_w.iter_mut().take((avail - dist) as usize) {
        *item += 1;
    }
    let mut col_x = vec![0_i64; cols];
    let mut x = padding;
    for c in 0..cols {
        col_x[c] = x;
        x += track_w[c] + if c + 1 < cols { col_gap } else { 0 };
    }
    let natural_w = x + padding;
    let mut y = padding;
    for (r, row) in kids.chunks(cols).enumerate() {
        if r > 0 {
            y += row_gap;
        }
        let row_h = row
            .iter()
            .map(|k| i64::from(k.size.height().units()))
            .max()
            .unwrap_or(0);
        for (c, kid) in row.iter().enumerate() {
            let kx = i64::from(kid.position.x.units());
            let ky = i64::from(kid.position.y.units());
            let kw = i64::from(kid.size.width().units());
            let kh = i64::from(kid.size.height().units());
            if kx != col_x[c] || kw > track_w[c] {
                return Err(format!(
                    "grid cell ({r},{c}) x={kx},w={kw} outside track x={},w={}",
                    col_x[c], track_w[c]
                ));
            }
            if ky < y || ky + kh > y + row_h {
                return Err(format!(
                    "grid cell ({r},{c}) y={ky},h={kh} outside row y={y},h={row_h}"
                ));
            }
        }
        y += row_h;
    }
    let natural = (natural_w, y + padding);
    let overflow = expected_overflow(natural, laid.constraint);
    if laid.overflow != overflow {
        return Err(format!("grid overflow {:?} != {overflow:?}", laid.overflow));
    }
    Ok(())
}

/// `height` in 1/64 pixel.
fn height_of(height: HeightSpec, tokens: &Tokens) -> i64 {
    match height {
        HeightSpec::Lines { size, count } => {
            i64::from(tokens.line_height(size).unwrap().units()) * i64::from(count)
        }
        HeightSpec::Token(token) => tokens.size(token).units().into(),
    }
}

fn check_fixed_height(
    laid: &TreeBox,
    kids: &[&TreeBox],
    fixed: FixedHeight,
    tokens: &Tokens,
) -> Result<(), String> {
    let target = height_of(fixed.spec(), tokens);
    let child_w = kids
        .first()
        .map_or(0, |kid| i64::from(kid.size.width().units()));
    if let Some(kid) = kids.first() {
        if i64::from(kid.size.height().units()) != target {
            return Err(format!(
                "fixed-height child h={} != target {target}",
                kid.size.height().units()
            ));
        }
        if kid.position.x != Fx::ZERO || kid.position.y != Fx::ZERO {
            return Err("fixed-height child not at origin".to_string());
        }
    }
    let natural = (child_w, target);
    let overflow = expected_overflow(natural, laid.constraint);
    if laid.overflow != overflow {
        return Err(format!(
            "fixed-height overflow {:?} != {overflow:?}",
            laid.overflow
        ));
    }
    Ok(())
}

fn check_scroll(laid: &TreeBox, kids: &[&TreeBox], axis: Axis, request: Fx) -> Result<(), String> {
    if laid.overflow != Overflow::default() {
        return Err("scroll container marks overflow".to_string());
    }
    let (viewport, across) = lengths(laid.size, axis);
    let content = match kids {
        [] => 0,
        [kid] => {
            let (start, cross_start) = oriented(kid.position.x, kid.position.y, axis);
            let (length, cross_length) = lengths(kid.size, axis);
            if start != 0 || cross_start < 0 || cross_start + cross_length > across {
                return Err("scroll content outside viewport".to_string());
            }
            length
        }
        _ => return Err("scroll has more than one child".to_string()),
    };
    let (offset, cross_offset) = oriented(laid.scroll.x, laid.scroll.y, axis);
    let range = (content - viewport).max(0);
    let wanted = i64::from(request.units()).clamp(0, range);
    if cross_offset != 0 || offset < 0 || offset > range || offset != wanted {
        return Err(format!("scroll offset {offset} != wanted {wanted}"));
    }
    Ok(())
}

fn group(number: u64, fonts: &mut FontSet) -> Result<Option<Beyond>, String> {
    let mut rng = SplitMix64::new(SEED + number);
    let tokens = tokens_for_group(number);
    let mut drafts = tree(&mut rng);
    let mut constraint = root(&mut rng);
    let out_of_range = (number % OUT_OF_RANGE_EVERY == OUT_OF_RANGE_EVERY - 1)
        .then(|| beyond(&mut rng, &mut drafts, &mut constraint));
    let spec = spec(&drafts, 0);
    let first = attempt(&spec, constraint, &tokens, fonts)?;
    if let Some(input) = out_of_range {
        return match first {
            Err(LayoutError::InputOutOfRange) => Ok(Some(input)),
            other => Err(format!("{input:?} out of range gave {other:?}")),
        };
    }
    let first = first.map_err(|error| format!("layout failed with {error:?}"))?;
    let mut parts = Vec::new();
    preorder(&spec, &mut parts);
    check(&first, &parts, &tokens)?;
    let second = attempt(&spec, constraint, &tokens, fonts)?
        .map_err(|error| format!("second layout failed with {error:?}"))?;
    if first.text() != second.text() {
        return Err("two layouts wrote different text".to_string());
    }
    Ok(None)
}

#[test]
fn container_property_suite_holds_across_all_font_tiers() {
    let mut fonts = fonts();
    let mut beyond = Vec::new();
    for number in 0..GROUPS {
        match group(number, &mut fonts) {
            Ok(Some(input)) => beyond.push(input),
            Ok(None) => {}
            Err(why) => panic!("seed {:#x}, group {number}: {why}", SEED + number),
        }
    }
    assert_eq!(beyond.len() as u64, GROUPS / OUT_OF_RANGE_EVERY);
    for input in [
        Beyond::RootSide,
        Beyond::MinAboveMax,
        Beyond::LeafSide,
        Beyond::Request,
        Beyond::GridInvalid,
        Beyond::FixedHeightTooTall,
    ] {
        assert!(beyond.contains(&input), "no group hit {input:?}");
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Change {
    Value,
    Children,
    State,
    Constraint,
    Tokens,
}

fn mutate(
    rng: &mut SplitMix64,
    drafts: &mut Vec<Draft>,
    tree: &mut Tree<Layouts>,
    constraint: &mut Constraint,
    tokens: &mut Tokens,
) -> Change {
    let mut texts = 0;
    match rng.below(5) {
        0 => {
            let idx = rng.below(drafts.len());
            drafts[idx].part = match &drafts[idx].part {
                // Mostly a small change of the content, so that it can take
                // over some of its lines before.
                Part::Measured(slip) if rng.below(4) != 0 => {
                    Part::Measured(changed_slip(rng, slip))
                }
                // Mostly another place.
                Part::List(old) if rng.below(4) != 0 => {
                    let mut asked = list(rng);
                    asked.spacing = old.spacing;
                    Part::List(asked)
                }
                _ => part(rng, &mut texts),
            };
            Change::Value
        }
        1 if drafts.len() > 1 && rng.below(2) == 0 => {
            let removed = 1 + rng.below(drafts.len() - 1);
            for draft in drafts.iter_mut() {
                draft.children.retain(|&c| c != removed);
            }
            Change::Children
        }
        1 => {
            let parent = rng.below(drafts.len());
            let index = drafts.len();
            drafts.push(Draft {
                part: part(rng, &mut texts),
                depth: drafts[parent].depth + 1,
                children: Vec::new(),
            });
            let at = rng.below(drafts[parent].children.len() + 1);
            drafts[parent].children.insert(at, index);
            Change::Children
        }
        2 => {
            let scrolls: Vec<WidgetId> = tree
                .preorder()
                .into_iter()
                .filter(|&id| matches!(tree.control(id), Some(Part::Scroll(..))))
                .collect();
            if scrolls.is_empty() {
                *constraint = root(rng);
                return Change::Constraint;
            }
            let id = scrolls[rng.below(scrolls.len())];
            tree.node_mut(id).unwrap().state = request(rng);
            Change::State
        }
        3 => {
            *constraint = root(rng);
            Change::Constraint
        }
        _ => {
            let tier = FontTier::ALL[rng.below(FontTier::ALL.len())];
            let contrast = if rng.below(2) == 0 {
                ContrastMode::Standard
            } else {
                ContrastMode::HighContrast
            };
            *tokens = Tokens::for_appearance(Appearance::new(contrast, tier));
            Change::Tokens
        }
    }
}

fn changed_group(
    number: u64,
    fonts: &mut FontSet,
    slips: &mut Slips,
) -> Result<Vec<Change>, String> {
    let mut rng = SplitMix64::new(SEED + number);
    let mut tokens = tokens_for_group(number);
    let mut drafts = tree(&mut rng);
    let mut constraint = root(&mut rng);
    let mut tree = build(&spec(&drafts, 0));
    let (mut kept, _) = relayout(&tree, constraint, &tokens, fonts, 0, None)
        .map_err(|error| format!("first layout failed with {error:?}"))?;
    let mut changes = Vec::with_capacity(CHANGES);
    for _ in 0..CHANGES {
        let change = mutate(
            &mut rng,
            &mut drafts,
            &mut tree,
            &mut constraint,
            &mut tokens,
        );
        if matches!(change, Change::Value | Change::Children) {
            rebuild(&mut tree, &spec(&drafts, 0));
        }
        changes.push(change);
        let again = catch_unwind(AssertUnwindSafe(|| {
            relayout(&tree, constraint, &tokens, fonts, 0, Some(&kept))
        }))
        .map_err(|_| format!("{change:?}: incremental relayout panicked"))?;
        let whole = catch_unwind(AssertUnwindSafe(|| {
            relayout(&tree, constraint, &tokens, fonts, 0, None)
        }))
        .map_err(|_| format!("{change:?}: whole relayout panicked"))?;
        match (again, whole) {
            (Ok((again, _)), Ok((whole, _))) => {
                if again.tree.text() != whole.tree.text() || again.tree != whole.tree {
                    return Err(format!("{change:?}: incremental differs from whole layout"));
                }
                slips.count(&kept, &again);
                kept = again;
            }
            (Err(a), Err(w)) if a == w => break,
            (a, w) => {
                return Err(format!(
                    "{change:?}: incremental {:?} != whole {:?}",
                    a.err(),
                    w.err()
                ));
            }
        }
    }
    Ok(changes)
}

#[test]
fn container_incremental_relayout_matches_whole_layout() {
    let mut fonts = fonts();
    let mut seen = Vec::new();
    let mut slips = Slips::default();
    for number in (0..GROUPS).filter(|n| n % OUT_OF_RANGE_EVERY != OUT_OF_RANGE_EVERY - 1) {
        match changed_group(number, &mut fonts, &mut slips) {
            Ok(changes) => seen.extend(changes),
            Err(why) => panic!("seed {:#x}, group {number}: {why}", SEED + number),
        }
    }
    for change in [
        Change::Value,
        Change::Children,
        Change::State,
        Change::Constraint,
        Change::Tokens,
    ] {
        assert!(seen.contains(&change), "no group hit {change:?}");
    }
    assert!(slips.all_seen(), "{slips:?}");
}
