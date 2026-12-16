//! Two-level intra-surface focus navigation, page-switch focus restoration,
//! focus-chain permission filtering, Tab-order traversal, and pure-integer
//! spatial navigation over [`LayoutResult`].
//!
//! All data structures use deterministic ordered containers (`BTreeMap`,
//! `BTreeSet`, `Vec`) and integer fixed-point (`Fx` / `i128`) geometry with no
//! floating-point arithmetic and no hash containers.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use kosmo_types::Rect;

use crate::focus::{EffectiveGen, FocusEvent, RegionGen, Stamp};
use crate::hit::{LayoutError, LayoutResult, Placed};
use crate::tree::{Key, MAX_DEPTH, WidgetId};

/// Identifier of an application page whose focus target is saved and restored
/// across page switches.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct PageId(u64);

impl PageId {
    /// Constructs a page identifier from `value`.
    pub const fn new(value: u64) -> PageId {
        PageId(value)
    }

    /// Returns the numeric value.
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// Identifier of an independently focused region within a surface or page.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct RegionId(u64);

impl RegionId {
    /// Constructs a region identifier from `value`.
    pub const fn new(value: u64) -> RegionId {
        RegionId(value)
    }

    /// Returns the numeric value.
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// Identifier of a focus scope (such as a page root, region, popup, or modal
/// dialog) that bounds Tab-order and spatial navigation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct ScopeId(u64);

impl ScopeId {
    /// Constructs a scope identifier from `value`.
    pub const fn new(value: u64) -> ScopeId {
        ScopeId(value)
    }

    /// Returns the numeric value.
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// Cardinal direction for geometric spatial navigation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum NavDirection {
    /// Move focus upward.
    Up,
    /// Move focus downward.
    Down,
    /// Move focus leftward.
    Left,
    /// Move focus rightward.
    Right,
}

/// Boundary behavior when Tab-order traversal reaches either end of a focus
/// scope.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum ScopeWrap {
    /// Wrap from the last focusable target to the first (and vice versa).
    /// Modal dialogs and popups use `Wrap` so Tab never escapes the active
    /// scope.
    #[default]
    Wrap,
    /// Stop at the scope boundary and return `None` so the navigation command
    /// may bubble to an enclosing scope.
    Clamp,
}

/// Navigation policy configured on a focus scope.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum NavPolicy {
    /// Deterministic Tab-order traversal (`tab_index` then preorder).
    #[default]
    TabOrder,
    /// Four-way geometric spatial navigation over [`LayoutResult`].
    Spatial,
    /// Custom application-defined navigation policy.
    Custom,
}

/// Reason a focus transfer or navigation request was refused.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FocusError {
    /// The requester lacks focus-chain permission to move focus to the target.
    PermissionDenied,
    /// The target does not exist, or is hidden, disabled, or not focusable.
    NotFocusable,
    /// The target lies outside the active page or active focus scope.
    OutsideScope,
    /// Advancing the region focus generation would overflow `u64::MAX`.
    GenerationExhausted,
}

impl fmt::Display for FocusError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            FocusError::PermissionDenied => "permission-denied",
            FocusError::NotFocusable => "not-focusable",
            FocusError::OutsideScope => "outside-scope",
            FocusError::GenerationExhausted => "generation-exhausted",
        })
    }
}

impl std::error::Error for FocusError {}

/// Focus metadata for one control node in a [`FocusTree`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FocusNode {
    /// Control identity.
    pub widget: WidgetId,
    /// Stable view key used to restore focus across page switches and view
    /// rebuilds.
    pub key: Key,
    /// Parent control identity, or `None` for the root.
    pub parent: Option<WidgetId>,
    /// Enclosing page.
    pub page: PageId,
    /// Enclosing region.
    pub region: RegionId,
    /// Enclosing focus scope.
    pub scope: ScopeId,
    /// Whether this control can accept focus.
    pub focusable: bool,
    /// Whether this control is currently visible.
    pub visible: bool,
    /// Whether this control is currently enabled.
    pub enabled: bool,
    /// Optional explicit Tab order index (ascending before implicit preorder
    /// controls).
    pub tab_index: Option<u32>,
    /// Deterministic tree preorder rank (`0` is root).
    pub preorder: usize,
}

impl FocusNode {
    /// Returns `true` iff the node is focusable, visible, and enabled.
    pub const fn is_valid_target(&self) -> bool {
        self.focusable && self.visible && self.enabled
    }
}

/// Ordered snapshot of controls and their focus metadata for navigation,
/// permission checks, and page-switch restoration.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FocusTree {
    nodes: Vec<FocusNode>,
    index_by_widget: BTreeMap<WidgetId, usize>,
}

impl FocusTree {
    /// Constructs an empty focus tree.
    pub fn new() -> FocusTree {
        FocusTree::default()
    }

    /// Appends `node` in preorder. Its `preorder` rank is assigned
    /// monotonically to its insertion index.
    pub fn push(&mut self, mut node: FocusNode) {
        if let Some(&existing) = self.index_by_widget.get(&node.widget) {
            node.preorder = existing;
            if let Some(slot) = self.nodes.get_mut(existing) {
                *slot = node;
            }
            return;
        }
        let rank = self.nodes.len();
        node.preorder = rank;
        self.index_by_widget.insert(node.widget, rank);
        self.nodes.push(node);
    }

    /// Returns all nodes in preorder.
    pub fn nodes(&self) -> &[FocusNode] {
        &self.nodes
    }

    /// Looks up a node by [`WidgetId`].
    pub fn get(&self, widget: WidgetId) -> Option<&FocusNode> {
        let &idx = self.index_by_widget.get(&widget)?;
        self.nodes.get(idx)
    }

    /// Looks up a mutable node by [`WidgetId`].
    pub fn get_mut(&mut self, widget: WidgetId) -> Option<&mut FocusNode> {
        let &idx = self.index_by_widget.get(&widget)?;
        self.nodes.get_mut(idx)
    }

    /// Returns `true` when `ancestor` is equal to `node` or lies on `node`'s
    /// parent chain (bounded by [`MAX_DEPTH`]).
    pub fn is_ancestor_or_eq(&self, ancestor: WidgetId, node: WidgetId) -> bool {
        let mut cursor = Some(node);
        let mut steps = 0_usize;
        while let Some(id) = cursor {
            if id == ancestor {
                return true;
            }
            if steps >= MAX_DEPTH {
                return false;
            }
            steps += 1;
            cursor = self.get(id).and_then(|entry| entry.parent);
        }
        false
    }

    /// Returns all valid focus targets in `scope` on `page` in deterministic
    /// Tab order: explicit `tab_index` ascending first, then remaining targets
    /// in tree preorder.
    pub fn tab_order(&self, page: PageId, scope: ScopeId) -> Vec<WidgetId> {
        let mut targets: Vec<&FocusNode> = self
            .nodes
            .iter()
            .filter(|node| node.page == page && node.scope == scope && node.is_valid_target())
            .collect();
        targets.sort_by_key(|node| {
            (
                node.tab_index.is_none(),
                node.tab_index.unwrap_or(u32::MAX),
                node.preorder,
            )
        });
        targets.into_iter().map(|node| node.widget).collect()
    }

    /// Finds the first valid target matching `(page, region, key)` in preorder.
    pub fn find_valid_by_key(&self, page: PageId, region: RegionId, key: Key) -> Option<WidgetId> {
        self.nodes.iter().find_map(|node| {
            (node.page == page
                && node.region == region
                && node.key == key
                && node.is_valid_target())
            .then_some(node.widget)
        })
    }

    /// Finds the first valid target in `(page, region)` in preorder.
    pub fn first_valid_in_region(&self, page: PageId, region: RegionId) -> Option<WidgetId> {
        self.nodes.iter().find_map(|node| {
            (node.page == page && node.region == region && node.is_valid_target())
                .then_some(node.widget)
        })
    }

    /// Finds the first valid target on `page` in preorder.
    pub fn first_valid_on_page(&self, page: PageId) -> Option<WidgetId> {
        self.nodes
            .iter()
            .find_map(|node| (node.page == page && node.is_valid_target()).then_some(node.widget))
    }
}

/// Computes the next focusable target in Tab order within `(page, scope)`.
///
/// When `current` is absent or no longer valid in the scope, selects the first
/// target in Tab order (or `None` if the scope has no valid target).
pub fn tab_next(
    tree: &FocusTree,
    page: PageId,
    scope: ScopeId,
    current: Option<WidgetId>,
    wrap: ScopeWrap,
) -> Option<WidgetId> {
    let order = tree.tab_order(page, scope);
    if order.is_empty() {
        return None;
    }
    let Some(cur) = current else {
        return order.first().copied();
    };
    let Some(pos) = order.iter().position(|&id| id == cur) else {
        return order.first().copied();
    };
    if let Some(&next) = order.get(pos + 1) {
        Some(next)
    } else if wrap == ScopeWrap::Wrap {
        order.first().copied()
    } else {
        None
    }
}

/// Computes the previous focusable target in Tab order within `(page, scope)`.
///
/// Exact reverse of [`tab_next`]: when `current` is absent or no longer valid,
/// selects the last target in Tab order.
pub fn tab_prev(
    tree: &FocusTree,
    page: PageId,
    scope: ScopeId,
    current: Option<WidgetId>,
    wrap: ScopeWrap,
) -> Option<WidgetId> {
    let order = tree.tab_order(page, scope);
    if order.is_empty() {
        return None;
    }
    let Some(cur) = current else {
        return order.last().copied();
    };
    let Some(pos) = order.iter().position(|&id| id == cur) else {
        return order.last().copied();
    };
    if pos > 0 {
        order.get(pos - 1).copied()
    } else if wrap == ScopeWrap::Wrap {
        order.last().copied()
    } else {
        None
    }
}

/// Pure-integer geometric spatial navigation over [`LayoutResult`].
///
/// Computes visible clipped boxes for every node in `layout` (respecting
/// ancestor scroll offsets and clipping), filters valid
/// focusable candidates in `(page, scope)` lying strictly in `direction` from
/// `current`, and picks the minimum-cost candidate using exact `i128` fixed-point
/// arithmetic (no floating-point math):
///
/// 1. Orthogonal-axis overlap preferred (`0` when projections overlap, `1`
///    otherwise);
/// 2. Smallest non-negative primary-axis gap;
/// 3. Smallest perpendicular center-to-center distance;
/// 4. Smallest primary center-to-center distance;
/// 5. Smallest tree `preorder` rank as deterministic tie-breaker.
///
/// Returns `Ok(None)` when no candidate exists in `direction` so callers leave
/// focus unchanged and bubble the navigation command outward.
pub fn spatial_navigate(
    layout: &LayoutResult,
    tree: &FocusTree,
    page: PageId,
    scope: ScopeId,
    current: WidgetId,
    direction: NavDirection,
) -> Result<Option<WidgetId>, LayoutError> {
    let boxes = layout.boxes();
    let mut placed: Vec<Placed> = Vec::with_capacity(boxes.len());
    let mut visible_rects: BTreeMap<WidgetId, Rect> = BTreeMap::new();
    for layout_box in boxes {
        let parent = layout_box
            .parent
            .and_then(|index| placed.get(index))
            .copied();
        let place = Placed::of(parent, layout_box)?;
        placed.push(place);
        visible_rects.insert(layout_box.widget, place.visible);
    }

    let Some(&origin_rect) = visible_rects.get(&current) else {
        return Ok(None);
    };
    let Some(origin_edges) = rect_edges(origin_rect) else {
        return Ok(None);
    };

    let mut best: Option<(SpatialScore, WidgetId)> = None;
    for node in tree.nodes() {
        if node.widget == current
            || node.page != page
            || node.scope != scope
            || !node.is_valid_target()
        {
            continue;
        }
        let Some(&cand_rect) = visible_rects.get(&node.widget) else {
            continue;
        };
        let Some(cand_edges) = rect_edges(cand_rect) else {
            continue;
        };
        if let Some(score) = spatial_score(origin_edges, cand_edges, direction, node.preorder) {
            match best {
                Some((best_score, _)) if score >= best_score => {}
                _ => best = Some((score, node.widget)),
            }
        }
    }
    Ok(best.map(|(_, widget)| widget))
}

#[derive(Clone, Copy)]
struct RectEdges {
    x0: i128,
    y0: i128,
    x1: i128,
    y1: i128,
    /// Twice the horizontal center (`x0 + x1`), avoiding division.
    cx2: i128,
    /// Twice the vertical center (`y0 + y1`), avoiding division.
    cy2: i128,
}

fn rect_edges(rect: Rect) -> Option<RectEdges> {
    let w = i128::from(rect.size().width().units());
    let h = i128::from(rect.size().height().units());
    if w <= 0 || h <= 0 {
        return None;
    }
    let x0 = i128::from(rect.origin().x.units());
    let y0 = i128::from(rect.origin().y.units());
    let x1 = x0 + w;
    let y1 = y0 + h;
    Some(RectEdges {
        x0,
        y0,
        x1,
        y1,
        cx2: x0 + x1,
        cy2: y0 + y1,
    })
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct SpatialScore(u8, i128, i128, i128, usize);

fn spatial_score(
    a: RectEdges,
    b: RectEdges,
    direction: NavDirection,
    preorder: usize,
) -> Option<SpatialScore> {
    let (in_dir, overlaps_perp, primary_gap, perp_dist, primary_dist) = match direction {
        NavDirection::Right => (
            b.cx2 > a.cx2 && b.x0 >= a.x0 && b.x1 > a.x1,
            a.y1.min(b.y1) > a.y0.max(b.y0),
            (b.x0 - a.x1).max(0),
            (b.cy2 - a.cy2).abs(),
            (b.cx2 - a.cx2).abs(),
        ),
        NavDirection::Left => (
            b.cx2 < a.cx2 && b.x1 <= a.x1 && b.x0 < a.x0,
            a.y1.min(b.y1) > a.y0.max(b.y0),
            (a.x0 - b.x1).max(0),
            (b.cy2 - a.cy2).abs(),
            (b.cx2 - a.cx2).abs(),
        ),
        NavDirection::Down => (
            b.cy2 > a.cy2 && b.y0 >= a.y0 && b.y1 > a.y1,
            a.x1.min(b.x1) > a.x0.max(b.x0),
            (b.y0 - a.y1).max(0),
            (b.cx2 - a.cx2).abs(),
            (b.cy2 - a.cy2).abs(),
        ),
        NavDirection::Up => (
            b.cy2 < a.cy2 && b.y1 <= a.y1 && b.y0 < a.y0,
            a.x1.min(b.x1) > a.x0.max(b.x0),
            (a.y0 - b.y1).max(0),
            (b.cx2 - a.cx2).abs(),
            (b.cy2 - a.cy2).abs(),
        ),
    };
    if !in_dir {
        return None;
    }
    let no_overlap = u8::from(!overlaps_perp);
    Some(SpatialScore(
        no_overlap,
        primary_gap,
        perp_dist,
        primary_dist,
        preorder,
    ))
}

/// Checks whether `requester` has permission to move focus from `current` to
/// `target` within `(active_page, active_scope)`.
///
/// Permission rules:
/// - `target` must exist in `tree`, be valid (`focusable && visible && enabled`),
///   and belong to `(active_page, active_scope)`.
/// - When `current` is `Some(cur)`:
///   - An ancestor of `cur` (or `cur` itself) may transfer focus to any valid
///     node within `requester`'s own subtree (covering subtree transfer,
///     ancestor reclaim, and holder handoff to a descendant).
///   - The current holder (`requester == cur`) may also return focus to its
///     direct ancestor (`parent(requester) == Some(target)`).
///   - Any other transfer (such as a sibling subtree attempting to steal
///     focus, or jumping to a non-direct ancestor) fails with
///     [`FocusError::PermissionDenied`].
/// - When `current` is `None`:
///   - `requester` may move focus to a valid node in its own subtree.
pub fn check_focus_transfer(
    tree: &FocusTree,
    active_page: PageId,
    active_scope: ScopeId,
    requester: WidgetId,
    current: Option<WidgetId>,
    target: WidgetId,
) -> Result<(), FocusError> {
    let Some(target_node) = tree.get(target) else {
        return Err(FocusError::NotFocusable);
    };
    if target_node.page != active_page || target_node.scope != active_scope {
        return Err(FocusError::OutsideScope);
    }
    if !target_node.is_valid_target() {
        return Err(FocusError::NotFocusable);
    }
    let Some(req_node) = tree.get(requester) else {
        return Err(FocusError::PermissionDenied);
    };
    if req_node.page != active_page {
        return Err(FocusError::PermissionDenied);
    }

    let in_requester_subtree = tree.is_ancestor_or_eq(requester, target);
    let permitted = match current {
        Some(cur) => {
            let controls_current = tree.is_ancestor_or_eq(requester, cur);
            let direct_ancestor_return = requester == cur && req_node.parent == Some(target);
            (controls_current && in_requester_subtree) || direct_ancestor_return
        }
        None => in_requester_subtree,
    };
    if permitted {
        Ok(())
    } else {
        Err(FocusError::PermissionDenied)
    }
}

/// Builds the permission-filtered focus chain from `focused` upward within
/// `(active_page, active_scope)` and `permitted_root` (if specified).
///
/// Stops before any node on a background page, outside `active_scope`,
/// invisible, or above `permitted_root`, guaranteeing that commands and focus
/// queries never cross page or permission boundaries.
pub fn filter_focus_chain(
    tree: &FocusTree,
    active_page: PageId,
    active_scope: ScopeId,
    permitted_root: Option<WidgetId>,
    focused: Option<WidgetId>,
) -> Vec<WidgetId> {
    let Some(start) = focused else {
        return Vec::new();
    };
    if let Some(root) = permitted_root
        && !tree.is_ancestor_or_eq(root, start)
    {
        return Vec::new();
    }
    let mut chain = Vec::new();
    let mut visited = BTreeSet::new();
    let mut cursor = Some(start);
    while let Some(id) = cursor {
        if chain.len() >= MAX_DEPTH || !visited.insert(id) {
            break;
        }
        let Some(node) = tree.get(id) else {
            break;
        };
        if node.page != active_page || node.scope != active_scope || !node.visible {
            break;
        }
        chain.push(id);
        if permitted_root == Some(id) {
            break;
        }
        cursor = node.parent;
    }
    chain
}

/// Outcome of a focus transition managed by [`FocusManager`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FocusTransition {
    /// Previously focused control, if any.
    pub previous_widget: Option<WidgetId>,
    /// Newly focused control, if any.
    pub current_widget: Option<WidgetId>,
    /// Previously focused region, if any.
    pub previous_region: Option<RegionId>,
    /// Newly focused region, if any.
    pub current_region: Option<RegionId>,
    /// Updated effective generation after the transition.
    pub effective_gen: EffectiveGen,
    /// Focus events emitted (`Lost` for departed region, `Gained` for entered
    /// region when region changed).
    pub events: Vec<FocusEvent>,
}

/// Multi-page, multi-region intra-surface focus coordinator.
///
/// Tracks the active page, active scope, active region and focused widget,
/// saves and restores `(RegionId, Key)` per page across page switches,
/// enforces focus-chain permissions, and advances [`RegionGen`] whenever focus
/// crosses region or page boundaries or a focused target disappears.
#[derive(Clone, Debug)]
pub struct FocusManager {
    active_page: PageId,
    active_scope: ScopeId,
    active_region: Option<RegionId>,
    focused: Option<WidgetId>,
    stamp: Stamp,
    region_gen: RegionGen,
    page_memory: BTreeMap<PageId, (RegionId, Key)>,
    region_defaults: BTreeMap<RegionId, Key>,
}

impl FocusManager {
    /// Creates a focus manager on `initial_page` and `initial_scope` with
    /// platform focus `stamp`.
    pub fn new(initial_page: PageId, initial_scope: ScopeId, stamp: Stamp) -> FocusManager {
        FocusManager {
            active_page: initial_page,
            active_scope: initial_scope,
            active_region: None,
            focused: None,
            stamp,
            region_gen: RegionGen::INITIAL,
            page_memory: BTreeMap::new(),
            region_defaults: BTreeMap::new(),
        }
    }

    /// Registers a default control `key` for `region` used as fallback when a
    /// saved page-focus target no longer exists.
    pub fn set_region_default(&mut self, region: RegionId, key: Key) {
        self.region_defaults.insert(region, key);
    }

    /// Updates the window-level [`Stamp`] (for example on a new `FocusIn`).
    pub fn set_stamp(&mut self, stamp: Stamp) {
        self.stamp = stamp;
    }

    /// Active page.
    pub const fn active_page(&self) -> PageId {
        self.active_page
    }

    /// Active focus scope.
    pub const fn active_scope(&self) -> ScopeId {
        self.active_scope
    }

    /// Active region, if a control is focused.
    pub const fn active_region(&self) -> Option<RegionId> {
        self.active_region
    }

    /// Currently focused control, if any.
    pub const fn focused(&self) -> Option<WidgetId> {
        self.focused
    }

    /// Current intra-surface [`RegionGen`].
    pub const fn region_gen(&self) -> RegionGen {
        self.region_gen
    }

    /// Synthesized effective generation `(Epoch, FocusGen, RegionGen)`.
    pub const fn effective_gen(&self) -> EffectiveGen {
        EffectiveGen::from_stamp(self.stamp, self.region_gen)
    }

    /// Saved `(RegionId, Key)` memory for `page`, if any.
    pub fn saved_for_page(&self, page: PageId) -> Option<(RegionId, Key)> {
        self.page_memory.get(&page).copied()
    }

    /// Requests focus transfer from `requester` to `target`, checking
    /// focus-chain permissions first.
    pub fn request_focus(
        &mut self,
        tree: &FocusTree,
        requester: WidgetId,
        target: WidgetId,
    ) -> Result<FocusTransition, FocusError> {
        check_focus_transfer(
            tree,
            self.active_page,
            self.active_scope,
            requester,
            self.focused,
            target,
        )?;
        self.apply_target(tree, Some(target), false)
    }

    /// Advances focus in Tab order within the active page and scope.
    ///
    /// Returns `Ok(None)` when `wrap == ScopeWrap::Clamp` and focus is already
    /// at the boundary, or when the scope has no valid focus target.
    pub fn focus_tab(
        &mut self,
        tree: &FocusTree,
        forward: bool,
        wrap: ScopeWrap,
    ) -> Result<Option<FocusTransition>, FocusError> {
        let next = if forward {
            tab_next(
                tree,
                self.active_page,
                self.active_scope,
                self.focused,
                wrap,
            )
        } else {
            tab_prev(
                tree,
                self.active_page,
                self.active_scope,
                self.focused,
                wrap,
            )
        };
        let Some(target) = next else {
            return Ok(None);
        };
        self.apply_target(tree, Some(target), false).map(Some)
    }

    /// Moves focus spatially in `direction` over `layout`.
    ///
    /// Returns `Ok(None)` when no candidate exists in `direction` (leaving
    /// focus unchanged so the event may bubble).
    pub fn focus_spatial(
        &mut self,
        layout: &LayoutResult,
        tree: &FocusTree,
        direction: NavDirection,
    ) -> Result<Option<FocusTransition>, LayoutError> {
        let Some(cur) = self.focused else {
            return Ok(None);
        };
        let Some(target) = spatial_navigate(
            layout,
            tree,
            self.active_page,
            self.active_scope,
            cur,
            direction,
        )?
        else {
            return Ok(None);
        };
        // Spatial navigation within the same page/scope only fails on
        // GenerationExhausted, in which case focus stays unchanged.
        match self.apply_target(tree, Some(target), false) {
            Ok(transition) => Ok(Some(transition)),
            Err(_) => Ok(None),
        }
    }

    /// Switches to `new_page` and `new_scope`, saving the current page's
    /// `(RegionId, Key)` and restoring the saved focus of `new_page` (or
    /// falling back deterministically to the region's default or first valid
    /// target on `new_page`).
    pub fn switch_page(
        &mut self,
        tree: &FocusTree,
        new_page: PageId,
        new_scope: ScopeId,
    ) -> Result<FocusTransition, FocusError> {
        if let Some(cur_widget) = self.focused
            && let Some(node) = tree.get(cur_widget)
            && node.page == self.active_page
        {
            self.page_memory
                .insert(self.active_page, (node.region, node.key));
        }

        let target = self.resolve_page_restore_target(tree, new_page, new_scope);
        let old_page = self.active_page;
        let old_scope = self.active_scope;
        self.active_page = new_page;
        self.active_scope = new_scope;
        match self.apply_target(tree, target, old_page != new_page) {
            Ok(transition) => Ok(transition),
            Err(err) => {
                self.active_page = old_page;
                self.active_scope = old_scope;
                Err(err)
            }
        }
    }

    /// Reconciles focus after `tree` mutates (controls hidden, disabled, or
    /// removed), guaranteeing that `focused()` always names a valid target in
    /// the active page/scope or `None` only when no valid target exists.
    pub fn reconcile(&mut self, tree: &FocusTree) -> Result<Option<FocusTransition>, FocusError> {
        let valid_current = self.focused.and_then(|id| tree.get(id)).is_some_and(|n| {
            n.page == self.active_page && n.scope == self.active_scope && n.is_valid_target()
        });
        if valid_current {
            return Ok(None);
        }
        let fallback = self.resolve_fallback_in_scope(tree, self.active_page, self.active_scope);
        if fallback == self.focused {
            return Ok(None);
        }
        self.apply_target(tree, fallback, true).map(Some)
    }

    fn resolve_page_restore_target(
        &self,
        tree: &FocusTree,
        page: PageId,
        scope: ScopeId,
    ) -> Option<WidgetId> {
        if let Some(&(saved_region, saved_key)) = self.page_memory.get(&page) {
            if let Some(restored) = tree
                .find_valid_by_key(page, saved_region, saved_key)
                .filter(|&id| tree.get(id).is_some_and(|n| n.scope == scope))
            {
                return Some(restored);
            }
            if let Some(&default_key) = self.region_defaults.get(&saved_region)
                && let Some(default_widget) = tree
                    .find_valid_by_key(page, saved_region, default_key)
                    .filter(|&id| tree.get(id).is_some_and(|n| n.scope == scope))
            {
                return Some(default_widget);
            }
            if let Some(region_first) = tree.nodes().iter().find_map(|node| {
                (node.page == page
                    && node.scope == scope
                    && node.region == saved_region
                    && node.is_valid_target())
                .then_some(node.widget)
            }) {
                return Some(region_first);
            }
        }
        tree.tab_order(page, scope).into_iter().next()
    }

    fn resolve_fallback_in_scope(
        &self,
        tree: &FocusTree,
        page: PageId,
        scope: ScopeId,
    ) -> Option<WidgetId> {
        if let Some(region) = self.active_region {
            if let Some(&default_key) = self.region_defaults.get(&region)
                && let Some(id) = tree
                    .find_valid_by_key(page, region, default_key)
                    .filter(|&w| tree.get(w).is_some_and(|n| n.scope == scope))
            {
                return Some(id);
            }
            if let Some(id) = tree.nodes().iter().find_map(|node| {
                (node.page == page
                    && node.scope == scope
                    && node.region == region
                    && node.is_valid_target())
                .then_some(node.widget)
            }) {
                return Some(id);
            }
        }
        tree.tab_order(page, scope).into_iter().next()
    }

    fn apply_target(
        &mut self,
        tree: &FocusTree,
        target: Option<WidgetId>,
        force_region_bump: bool,
    ) -> Result<FocusTransition, FocusError> {
        let new_region = target.and_then(|id| tree.get(id)).map(|node| node.region);
        let region_changed = force_region_bump || new_region != self.active_region;
        let old_eff = self.effective_gen();
        let next_region_gen = if region_changed {
            self.region_gen
                .next()
                .ok_or(FocusError::GenerationExhausted)?
        } else {
            self.region_gen
        };

        let previous_widget = self.focused;
        let previous_region = self.active_region;
        self.region_gen = next_region_gen;
        self.focused = target;
        self.active_region = new_region;

        if let Some(id) = target
            && let Some(node) = tree.get(id)
        {
            self.page_memory
                .insert(self.active_page, (node.region, node.key));
        }

        let new_eff = self.effective_gen();
        let mut events = Vec::new();
        if region_changed {
            if previous_region.is_some() {
                events.push(FocusEvent::Lost(old_eff));
            }
            if new_region.is_some() {
                events.push(FocusEvent::Gained(new_eff));
            }
        }
        Ok(FocusTransition {
            previous_widget,
            current_widget: target,
            previous_region,
            current_region: new_region,
            effective_gen: new_eff,
            events,
        })
    }
}
