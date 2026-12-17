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
///
/// Both [`NavPolicy::TabOrder`] and [`NavPolicy::Spatial`] allow framework
/// Tab-order and spatial navigation commands (distinguishing the scope's
/// primary navigation mode). Only [`NavPolicy::Custom`] declines default
/// framework navigation so navigation commands bubble outward to controls and
/// the application.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum NavPolicy {
    /// Deterministic Tab-order primary traversal (`tab_index` then preorder);
    /// four-way spatial navigation also remains available.
    #[default]
    TabOrder,
    /// Four-way geometric spatial primary navigation over [`LayoutResult`];
    /// Tab-order traversal also remains available.
    Spatial,
    /// Custom application-defined navigation policy (default framework
    /// Tab-order and spatial navigation decline and bubble to controls and the
    /// application).
    Custom,
}

/// Reason a focus tree construction, focus transfer, or navigation request was
/// refused.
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
    /// A node pushed to [`FocusTree`] duplicates an existing control identity
    /// or names a parent that has not been pushed yet.
    InvalidTreeOrder,
    /// A geometric spatial navigation query encountered a [`LayoutError`].
    Layout(LayoutError),
}

impl From<LayoutError> for FocusError {
    fn from(error: LayoutError) -> FocusError {
        FocusError::Layout(error)
    }
}

impl fmt::Display for FocusError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FocusError::PermissionDenied => f.write_str("permission-denied"),
            FocusError::NotFocusable => f.write_str("not-focusable"),
            FocusError::OutsideScope => f.write_str("outside-scope"),
            FocusError::GenerationExhausted => f.write_str("generation-exhausted"),
            FocusError::InvalidTreeOrder => f.write_str("invalid-tree-order"),
            FocusError::Layout(err) => write!(f, "layout-error:{err:?}"),
        }
    }
}

impl std::error::Error for FocusError {}

/// Focus metadata for one control node in a [`FocusTree`].
///
/// Structural identity (`widget`, `parent`, and `preorder`) is immutable once
/// inserted so mutable lookups via [`FocusTree::get_mut`] cannot corrupt
/// indices, parent links, or preorder invariants.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FocusNode {
    /// Control identity (immutable after construction).
    widget: WidgetId,
    /// Stable view key used to restore focus across page switches and view
    /// rebuilds.
    pub key: Key,
    /// Parent control identity, or `None` for the root (immutable after
    /// construction).
    parent: Option<WidgetId>,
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
    /// Deterministic tree preorder rank assigned by [`FocusTree::push`].
    preorder: usize,
}

impl FocusNode {
    /// Constructs a focusable, visible, enabled [`FocusNode`] with implicit
    /// preorder Tab traversal (`tab_index: None`).
    pub const fn new(
        widget: WidgetId,
        key: Key,
        parent: Option<WidgetId>,
        page: PageId,
        region: RegionId,
        scope: ScopeId,
    ) -> FocusNode {
        FocusNode {
            widget,
            key,
            parent,
            page,
            region,
            scope,
            focusable: true,
            visible: true,
            enabled: true,
            tab_index: None,
            preorder: 0,
        }
    }

    /// Returns the immutable control identity.
    pub const fn widget(&self) -> WidgetId {
        self.widget
    }

    /// Returns the immutable parent control identity, or `None` for a root.
    pub const fn parent(&self) -> Option<WidgetId> {
        self.parent
    }

    /// Sets whether this control can accept focus.
    pub const fn with_focusable(mut self, focusable: bool) -> FocusNode {
        self.focusable = focusable;
        self
    }

    /// Sets whether this control is visible.
    pub const fn with_visible(mut self, visible: bool) -> FocusNode {
        self.visible = visible;
        self
    }

    /// Sets whether this control is enabled.
    pub const fn with_enabled(mut self, enabled: bool) -> FocusNode {
        self.enabled = enabled;
        self
    }

    /// Sets an optional explicit Tab-order index.
    pub const fn with_tab_index(mut self, tab_index: Option<u32>) -> FocusNode {
        self.tab_index = tab_index;
        self
    }

    /// Returns the immutable preorder rank assigned by [`FocusTree::push`].
    pub const fn preorder(&self) -> usize {
        self.preorder
    }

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
    rightmost_path: Vec<WidgetId>,
    next_preorder: usize,
}

impl FocusTree {
    /// Constructs an empty focus tree.
    pub fn new() -> FocusTree {
        FocusTree::default()
    }

    /// Appends `node` in true tree preorder, validating that `node.widget` is
    /// not already present and that any named `node.parent` lies on the
    /// current rightmost path (so children of an earlier closed sibling cannot
    /// be appended out of preorder).
    ///
    /// Assigns a strictly increasing internal preorder rank to `node`.
    pub fn push(&mut self, mut node: FocusNode) -> Result<(), FocusError> {
        if self.index_by_widget.contains_key(&node.widget) {
            return Err(FocusError::InvalidTreeOrder);
        }
        match node.parent {
            Some(parent) => {
                let Some(pos) = self.rightmost_path.iter().rposition(|&id| id == parent) else {
                    return Err(FocusError::InvalidTreeOrder);
                };
                self.rightmost_path.truncate(pos + 1);
                self.rightmost_path.push(node.widget);
            }
            None => {
                self.rightmost_path.clear();
                self.rightmost_path.push(node.widget);
            }
        }
        let rank = self.next_preorder;
        self.next_preorder = self.next_preorder.saturating_add(1);
        node.preorder = rank;
        let idx = self.nodes.len();
        self.index_by_widget.insert(node.widget, idx);
        self.nodes.push(node);
        Ok(())
    }

    /// Removes `widget` and any of its descendants from the tree while
    /// preserving the relative preorder of all surviving nodes.
    ///
    /// Returns `true` when `widget` was present and removed.
    pub fn remove(&mut self, widget: WidgetId) -> bool {
        if !self.index_by_widget.contains_key(&widget) {
            return false;
        }
        let mut to_remove = BTreeSet::new();
        to_remove.insert(widget);
        // Because parents always precede children in `self.nodes`, a single
        // forward pass marks the entire subtree rooted at `widget`.
        for node in &self.nodes {
            if let Some(parent) = node.parent
                && to_remove.contains(&parent)
            {
                to_remove.insert(node.widget);
            }
        }
        self.nodes.retain(|node| !to_remove.contains(&node.widget));
        self.index_by_widget.clear();
        for (idx, node) in self.nodes.iter().enumerate() {
            self.index_by_widget.insert(node.widget, idx);
        }
        self.rebuild_rightmost_path();
        true
    }

    fn rebuild_rightmost_path(&mut self) {
        self.rightmost_path.clear();
        let Some(last) = self.nodes.last().map(|node| node.widget) else {
            return;
        };
        let mut cursor = Some(last);
        let mut steps = 0_usize;
        while let Some(id) = cursor {
            if steps >= MAX_DEPTH {
                break;
            }
            steps += 1;
            self.rightmost_path.push(id);
            cursor = self.get(id).and_then(|node| node.parent);
        }
        self.rightmost_path.reverse();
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

    /// Looks up a mutable node by [`WidgetId`]. The node's internal preorder
    /// rank remains private and immutable.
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
    /// in tree preorder. Ties on `tab_index` break by tree preorder.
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
    step_tab_order(&tree.tab_order(page, scope), current, wrap, true)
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
    step_tab_order(&tree.tab_order(page, scope), current, wrap, false)
}

/// Pure-integer geometric spatial navigation over [`LayoutResult`].
///
/// Computes visible clipped boxes for every node in `layout` (respecting
/// ancestor scroll offsets and clipping), filters valid focusable candidates
/// in `(page, scope)` lying strictly in `direction` from `current`, and picks
/// the minimum-cost candidate using exact `i128` fixed-point arithmetic (no
/// floating-point math) ordered by the 4-tuple:
///
/// 1. Orthogonal-axis overlap preferred (`0` when projections overlap, `1`
///    otherwise);
/// 2. Smallest non-negative primary-axis gap (`0` when overlapping on the
///    primary axis);
/// 3. Smallest perpendicular center-to-center distance;
/// 4. Smallest tree `preorder` rank as deterministic tie-breaker.
///
/// Returns `Ok(None)` when no candidate exists in `direction` or when
/// `current` has an empty visible rectangle (for example, completely scrolled
/// out of its viewport), so callers leave focus unchanged and bubble the
/// navigation command outward.
pub fn spatial_navigate(
    layout: &LayoutResult,
    tree: &FocusTree,
    page: PageId,
    scope: ScopeId,
    current: WidgetId,
    direction: NavDirection,
) -> Result<Option<WidgetId>, LayoutError> {
    spatial_navigate_within(layout, tree, page, scope, None, current, direction)
}

fn spatial_navigate_within(
    layout: &LayoutResult,
    tree: &FocusTree,
    page: PageId,
    scope: ScopeId,
    permitted_root: Option<WidgetId>,
    current: WidgetId,
    direction: NavDirection,
) -> Result<Option<WidgetId>, LayoutError> {
    if let Some(root) = permitted_root
        && !tree.is_ancestor_or_eq(root, current)
    {
        return Ok(None);
    }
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
        if let Some(root) = permitted_root
            && !tree.is_ancestor_or_eq(root, node.widget)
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
struct SpatialScore(u8, i128, i128, usize);

fn spatial_score(
    a: RectEdges,
    b: RectEdges,
    direction: NavDirection,
    preorder: usize,
) -> Option<SpatialScore> {
    let (in_dir, overlaps_perp, primary_gap, perp_dist) = match direction {
        NavDirection::Right => (
            b.cx2 > a.cx2 && b.x0 >= a.x0 && b.x1 > a.x1,
            a.y1.min(b.y1) > a.y0.max(b.y0),
            (b.x0 - a.x1).max(0),
            (b.cy2 - a.cy2).abs(),
        ),
        NavDirection::Left => (
            b.cx2 < a.cx2 && b.x1 <= a.x1 && b.x0 < a.x0,
            a.y1.min(b.y1) > a.y0.max(b.y0),
            (a.x0 - b.x1).max(0),
            (b.cy2 - a.cy2).abs(),
        ),
        NavDirection::Down => (
            b.cy2 > a.cy2 && b.y0 >= a.y0 && b.y1 > a.y1,
            a.x1.min(b.x1) > a.x0.max(b.x0),
            (b.y0 - a.y1).max(0),
            (b.cx2 - a.cx2).abs(),
        ),
        NavDirection::Up => (
            b.cy2 < a.cy2 && b.y1 <= a.y1 && b.y0 < a.y0,
            a.x1.min(b.x1) > a.x0.max(b.x0),
            (a.y0 - b.y1).max(0),
            (b.cx2 - a.cx2).abs(),
        ),
    };
    if !in_dir {
        return None;
    }
    let no_overlap = u8::from(!overlaps_perp);
    Some(SpatialScore(no_overlap, primary_gap, perp_dist, preorder))
}

/// Checks whether `requester` has permission to move focus from `current` to
/// `target` within `(active_page, active_scope)`.
///
/// Error precedence:
/// 1. Target missing -> [`FocusError::NotFocusable`].
/// 2. Target outside `(active_page, active_scope)` -> [`FocusError::OutsideScope`].
/// 3. Target hidden, disabled, or not focusable -> [`FocusError::NotFocusable`].
/// 4. Requester missing, hidden, disabled, outside `active_page`, or neither
///    in `active_scope` nor an ancestor of `target` -> [`FocusError::PermissionDenied`].
/// 5. Focus-chain rule:
///    - When `current` is `Some(cur)`: an ancestor of `cur` (or `cur` itself)
///      may transfer focus to any valid node within `requester`'s own subtree
///      (covering subtree transfer, ancestor reclaim, and holder handoff to a
///      descendant), or `requester == cur` may return focus to its direct
///      parent (`parent(requester) == Some(target)`). Any other transfer fails
///      with [`FocusError::PermissionDenied`].
///    - When `current` is `None`: `requester` may focus a valid node in its
///      own subtree.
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
    if req_node.page != active_page || !req_node.visible || !req_node.enabled {
        return Err(FocusError::PermissionDenied);
    }

    let in_requester_subtree = tree.is_ancestor_or_eq(requester, target);
    // Requester must belong to the active scope or be an enclosing ancestor of
    // the target (ancestor scope on the active page).
    if req_node.scope != active_scope && !in_requester_subtree {
        return Err(FocusError::PermissionDenied);
    }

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
    /// Whether this transition crossed a region/page boundary or reconciled a
    /// disappeared target, advancing [`RegionGen`].
    pub region_changed: bool,
    /// Updated effective generation after the transition.
    pub effective_gen: EffectiveGen,
    /// Focus events emitted (`Lost` for departed region, `Gained` for entered
    /// region when `region_changed` is `true`).
    pub events: Vec<FocusEvent>,
}

/// Saved pre-modal focus state returned by [`FocusManager::enter_modal_dialog`]
/// and consumed by [`FocusManager::exit_modal_dialog`] to restore focus to the
/// opener control.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModalFocusTrap {
    previous_page: PageId,
    previous_scope: ScopeId,
    previous_widget: Option<WidgetId>,
    previous_permitted_root: Option<WidgetId>,
    previous_dialog_scope_policy: Option<(NavPolicy, ScopeWrap)>,
    dialog_page: PageId,
    dialog_scope: ScopeId,
    dialog_root: WidgetId,
}

impl ModalFocusTrap {
    /// Root control of the trapped modal dialog subtree.
    pub const fn dialog_root(&self) -> WidgetId {
        self.dialog_root
    }

    /// Page activated for the modal dialog.
    pub const fn dialog_page(&self) -> PageId {
        self.dialog_page
    }

    /// Focus scope activated for the modal dialog.
    pub const fn dialog_scope(&self) -> ScopeId {
        self.dialog_scope
    }

    /// Control that held focus before the modal dialog opened, if any.
    pub const fn opener_widget(&self) -> Option<WidgetId> {
        self.previous_widget
    }
}

/// Multi-page, multi-region intra-surface focus coordinator.
///
/// Tracks the active page, active scope, per-scope navigation policy and wrap
/// mode, active region and focused widget; saves and restores
/// `(RegionId, Key)` per page across page switches; enforces focus-chain
/// permissions; and advances [`RegionGen`] whenever focus crosses region or
/// page boundaries or a focused target disappears.
///
/// When attached to [`Runtime`](crate::Runtime) via
/// [`Runtime::attach_focus_nav`](crate::Runtime::attach_focus_nav), the
/// runtime synchronizes this manager with its per-surface `FocusTable` so
/// there is a single [`RegionGen`] source of truth.
#[derive(Clone, Debug)]
pub struct FocusManager {
    active_page: PageId,
    active_scope: ScopeId,
    active_region: Option<RegionId>,
    focused: Option<WidgetId>,
    permitted_root: Option<WidgetId>,
    stamp: Stamp,
    region_gen: RegionGen,
    page_memory: BTreeMap<PageId, (RegionId, Key)>,
    region_defaults: BTreeMap<RegionId, Key>,
    scope_policies: BTreeMap<ScopeId, (NavPolicy, ScopeWrap)>,
}

impl FocusManager {
    /// Creates a focus manager on `initial_page` and `initial_scope` with
    /// platform focus `stamp` and [`RegionGen::INITIAL`].
    pub fn new(initial_page: PageId, initial_scope: ScopeId, stamp: Stamp) -> FocusManager {
        FocusManager::from_effective_gen(
            initial_page,
            initial_scope,
            EffectiveGen::from_stamp(stamp, RegionGen::INITIAL),
        )
    }

    /// Creates a focus manager initialized from an existing [`EffectiveGen`].
    pub fn from_effective_gen(
        initial_page: PageId,
        initial_scope: ScopeId,
        effective: EffectiveGen,
    ) -> FocusManager {
        FocusManager {
            active_page: initial_page,
            active_scope: initial_scope,
            active_region: None,
            focused: None,
            permitted_root: None,
            stamp: effective.stamp(),
            region_gen: effective.region,
            page_memory: BTreeMap::new(),
            region_defaults: BTreeMap::new(),
            scope_policies: BTreeMap::new(),
        }
    }

    /// Configures the navigation policy and Tab boundary wrap mode for
    /// `scope`.
    pub fn set_scope_policy(&mut self, scope: ScopeId, policy: NavPolicy, wrap: ScopeWrap) {
        self.scope_policies.insert(scope, (policy, wrap));
    }

    /// Configures only the Tab boundary wrap mode for `scope`, preserving its
    /// existing [`NavPolicy`] (or defaulting to [`NavPolicy::TabOrder`]).
    pub fn set_scope_wrap(&mut self, scope: ScopeId, wrap: ScopeWrap) {
        let policy = self
            .scope_policies
            .get(&scope)
            .map_or(NavPolicy::TabOrder, |&(p, _)| p);
        self.scope_policies.insert(scope, (policy, wrap));
    }

    /// Returns the configured `(NavPolicy, ScopeWrap)` for `scope` (defaulting
    /// to `(NavPolicy::TabOrder, ScopeWrap::Wrap)`).
    pub fn scope_policy(&self, scope: ScopeId) -> (NavPolicy, ScopeWrap) {
        self.scope_policies
            .get(&scope)
            .copied()
            .unwrap_or((NavPolicy::TabOrder, ScopeWrap::Wrap))
    }

    /// Returns the configured [`ScopeWrap`] for `scope` (defaulting to
    /// [`ScopeWrap::Wrap`]).
    pub fn scope_wrap(&self, scope: ScopeId) -> ScopeWrap {
        self.scope_policy(scope).1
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

    /// Synchronizes `region_gen` with the runtime's per-surface `FocusTable`
    /// so both share a single source of truth.
    pub(crate) fn sync_region_gen(&mut self, region_gen: RegionGen) {
        self.region_gen = region_gen;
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

    /// Optional subtree root constraining focus transfers, Tab order, and
    /// spatial navigation (for example while a modal dialog is open).
    pub const fn permitted_root(&self) -> Option<WidgetId> {
        self.permitted_root
    }

    /// Configures an optional subtree root that bounds focus transfers, Tab
    /// order, and spatial navigation.
    pub fn set_permitted_root(&mut self, root: Option<WidgetId>) {
        self.permitted_root = root;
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
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-ui::focus_nav");
        if let Some(root) = self.permitted_root
            && !tree.is_ancestor_or_eq(root, target)
        {
            return Err(FocusError::OutsideScope);
        }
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

    /// Advances focus in Tab order within the active page and scope using the
    /// scope's configured [`ScopeWrap`] policy.
    ///
    /// Returns `Ok(None)` when the active scope uses [`NavPolicy::Custom`],
    /// when its wrap policy is [`ScopeWrap::Clamp`] and focus is already at
    /// the boundary, or when the scope has no valid focus target.
    pub fn focus_tab(
        &mut self,
        tree: &FocusTree,
        forward: bool,
    ) -> Result<Option<FocusTransition>, FocusError> {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-ui::focus_nav");
        let (policy, wrap) = self.scope_policy(self.active_scope);
        if policy == NavPolicy::Custom {
            return Ok(None);
        }
        let next = if let Some(root) = self.permitted_root {
            let order: Vec<WidgetId> = tree
                .tab_order(self.active_page, self.active_scope)
                .into_iter()
                .filter(|&id| tree.is_ancestor_or_eq(root, id))
                .collect();
            step_tab_order(&order, self.focused, wrap, forward)
        } else if forward {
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
    /// Returns `Ok(None)` when the active scope uses [`NavPolicy::Custom`],
    /// when no control is focused, or when no candidate exists in `direction`
    /// (leaving focus unchanged so the navigation command may bubble).
    /// Propagates [`FocusError::Layout`] on layout errors and
    /// [`FocusError::GenerationExhausted`] when crossing a region boundary
    /// at `RegionGen(u64::MAX)`.
    pub fn focus_spatial(
        &mut self,
        layout: &LayoutResult,
        tree: &FocusTree,
        direction: NavDirection,
    ) -> Result<Option<FocusTransition>, FocusError> {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-ui::focus_nav");
        if self.scope_policy(self.active_scope).0 == NavPolicy::Custom {
            return Ok(None);
        }
        let Some(cur) = self.focused else {
            return Ok(None);
        };
        let Some(target) = spatial_navigate_within(
            layout,
            tree,
            self.active_page,
            self.active_scope,
            self.permitted_root,
            cur,
            direction,
        )?
        else {
            return Ok(None);
        };
        self.apply_target(tree, Some(target), false).map(Some)
    }

    /// Enters a modal dialog focus trap rooted at `dialog_root` inside
    /// `(dialog_page, dialog_scope)`.
    ///
    /// Activates [`ScopeWrap::Wrap`] on `dialog_scope`, sets
    /// `permitted_root = Some(dialog_root)`, focuses the first valid target
    /// within `dialog_root`, and advances [`RegionGen`] so stale background
    /// menus or buffered keys are invalidated.
    pub fn enter_modal_dialog(
        &mut self,
        tree: &FocusTree,
        dialog_page: PageId,
        dialog_scope: ScopeId,
        dialog_root: WidgetId,
    ) -> Result<(ModalFocusTrap, FocusTransition), FocusError> {
        let Some(root_node) = tree.get(dialog_root) else {
            return Err(FocusError::NotFocusable);
        };
        if root_node.page != dialog_page || root_node.scope != dialog_scope {
            return Err(FocusError::OutsideScope);
        }
        let trap = ModalFocusTrap {
            previous_page: self.active_page,
            previous_scope: self.active_scope,
            previous_widget: self.focused,
            previous_permitted_root: self.permitted_root,
            previous_dialog_scope_policy: self.scope_policies.get(&dialog_scope).copied(),
            dialog_page,
            dialog_scope,
            dialog_root,
        };
        let first_in_dialog = tree
            .tab_order(dialog_page, dialog_scope)
            .into_iter()
            .find(|&id| tree.is_ancestor_or_eq(dialog_root, id));

        self.set_scope_policy(dialog_scope, NavPolicy::TabOrder, ScopeWrap::Wrap);
        self.permitted_root = Some(dialog_root);
        self.active_page = dialog_page;
        self.active_scope = dialog_scope;
        match self.apply_target(tree, first_in_dialog, true) {
            Ok(transition) => Ok((trap, transition)),
            Err(err) => {
                self.restore_modal_state(&trap);
                Err(err)
            }
        }
    }

    /// Exits a modal dialog focus trap, restoring the pre-modal page, scope,
    /// `permitted_root`, and opener control (or deterministic fallback if the
    /// opener no longer exists).
    ///
    /// Returns [`FocusError::OutsideScope`] if `trap` does not match the
    /// currently active modal trap (for example on double-exit or when trying
    /// to exit an outer modal dialog while an inner modal dialog is still open).
    pub fn exit_modal_dialog(
        &mut self,
        tree: &FocusTree,
        trap: ModalFocusTrap,
    ) -> Result<FocusTransition, FocusError> {
        if self.permitted_root != Some(trap.dialog_root)
            || self.active_page != trap.dialog_page
            || self.active_scope != trap.dialog_scope
        {
            return Err(FocusError::OutsideScope);
        }
        let saved_page = self.active_page;
        let saved_scope = self.active_scope;
        let saved_root = self.permitted_root;
        let saved_policy = self.scope_policies.get(&trap.dialog_scope).copied();

        self.restore_modal_state(&trap);
        let opener_valid = trap.previous_widget.filter(|&id| {
            let in_root = trap
                .previous_permitted_root
                .is_none_or(|root| tree.is_ancestor_or_eq(root, id));
            in_root
                && tree.get(id).is_some_and(|n| {
                    n.page == trap.previous_page
                        && n.scope == trap.previous_scope
                        && n.is_valid_target()
                })
        });
        let target = opener_valid.or_else(|| {
            self.resolve_page_restore_target(tree, trap.previous_page, trap.previous_scope)
        });
        match self.apply_target(tree, target, true) {
            Ok(transition) => Ok(transition),
            Err(err) => {
                self.active_page = saved_page;
                self.active_scope = saved_scope;
                self.permitted_root = saved_root;
                match saved_policy {
                    Some((p, w)) => {
                        self.scope_policies.insert(trap.dialog_scope, (p, w));
                    }
                    None => {
                        self.scope_policies.remove(&trap.dialog_scope);
                    }
                }
                Err(err)
            }
        }
    }

    fn restore_modal_state(&mut self, trap: &ModalFocusTrap) {
        self.active_page = trap.previous_page;
        self.active_scope = trap.previous_scope;
        self.permitted_root = trap.previous_permitted_root;
        match trap.previous_dialog_scope_policy {
            Some((policy, wrap)) => {
                self.scope_policies
                    .insert(trap.dialog_scope, (policy, wrap));
            }
            None => {
                self.scope_policies.remove(&trap.dialog_scope);
            }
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
            let in_root = self
                .permitted_root
                .is_none_or(|root| tree.is_ancestor_or_eq(root, n.widget));
            in_root
                && n.page == self.active_page
                && n.scope == self.active_scope
                && n.is_valid_target()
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
        let allowed = |id: WidgetId| {
            self.permitted_root
                .is_none_or(|root| tree.is_ancestor_or_eq(root, id))
        };
        if let Some(&(saved_region, saved_key)) = self.page_memory.get(&page) {
            if let Some(restored) = tree
                .find_valid_by_key(page, saved_region, saved_key)
                .filter(|&id| allowed(id) && tree.get(id).is_some_and(|n| n.scope == scope))
            {
                return Some(restored);
            }
            if let Some(&default_key) = self.region_defaults.get(&saved_region)
                && let Some(default_widget) = tree
                    .find_valid_by_key(page, saved_region, default_key)
                    .filter(|&id| allowed(id) && tree.get(id).is_some_and(|n| n.scope == scope))
            {
                return Some(default_widget);
            }
            if let Some(region_first) = tree.nodes().iter().find_map(|node| {
                (node.page == page
                    && node.scope == scope
                    && node.region == saved_region
                    && node.is_valid_target()
                    && allowed(node.widget))
                .then_some(node.widget)
            }) {
                return Some(region_first);
            }
        }
        tree.tab_order(page, scope)
            .into_iter()
            .find(|&id| allowed(id))
    }

    fn resolve_fallback_in_scope(
        &self,
        tree: &FocusTree,
        page: PageId,
        scope: ScopeId,
    ) -> Option<WidgetId> {
        let allowed = |id: WidgetId| {
            self.permitted_root
                .is_none_or(|root| tree.is_ancestor_or_eq(root, id))
        };
        if let Some(region) = self.active_region {
            if let Some(&default_key) = self.region_defaults.get(&region)
                && let Some(id) = tree
                    .find_valid_by_key(page, region, default_key)
                    .filter(|&w| allowed(w) && tree.get(w).is_some_and(|n| n.scope == scope))
            {
                return Some(id);
            }
            if let Some(id) = tree.nodes().iter().find_map(|node| {
                (node.page == page
                    && node.scope == scope
                    && node.region == region
                    && node.is_valid_target()
                    && allowed(node.widget))
                .then_some(node.widget)
            }) {
                return Some(id);
            }
        }
        tree.tab_order(page, scope)
            .into_iter()
            .find(|&id| allowed(id))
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
            region_changed,
            effective_gen: new_eff,
            events,
        })
    }
}

fn step_tab_order(
    order: &[WidgetId],
    current: Option<WidgetId>,
    wrap: ScopeWrap,
    forward: bool,
) -> Option<WidgetId> {
    if order.is_empty() {
        return None;
    }
    let Some(cur) = current else {
        return if forward {
            order.first().copied()
        } else {
            order.last().copied()
        };
    };
    let Some(pos) = order.iter().position(|&id| id == cur) else {
        return if forward {
            order.first().copied()
        } else {
            order.last().copied()
        };
    };
    if forward {
        if let Some(&next) = order.get(pos + 1) {
            Some(next)
        } else if wrap == ScopeWrap::Wrap {
            order.first().copied()
        } else {
            None
        }
    } else if pos > 0 {
        order.get(pos - 1).copied()
    } else if wrap == ScopeWrap::Wrap {
        order.last().copied()
    } else {
        None
    }
}
