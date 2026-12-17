//! Deterministic display-matrix property tests and stand-in policy
//! replacement checks for `kosmo-wm`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "integration test assertions and fixtures"
)]

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;

use kosmo_types::{HidUsage, MonoTime};
use kosmo_wm::{
    DialogModality, FullscreenPolicy, MAX_MODAL_DEPTH, MAX_PAGE_SLOTS, MAX_POPUP_DEPTH,
    NavigationAction, PageLayoutSpec, PageSlotId, PageSplit, PolicyDecision, PolicyEvent,
    PolicyGlobalKey, PolicyLayer, PolicyOutputId, PolicyRect, PolicyRejectionReason, PolicyRole,
    PolicySessionId, PolicyViewId, PopupAnchor, RegionTarget, WindowPolicy, clamp_to_bounds,
    compute_page_slots, place_dialog, place_popup,
};

/// Frozen SplitMix64 seed for the 52-cell display matrix property suite.
const MATRIX_SEED: u64 = 0x6b6f_736d_0203_0203;

/// 13 logical display resolutions covering candidate handheld screens and
/// compact/host preview sizes.
const LOGICAL_SCREENS: [(u32, u32); 13] = [
    (1024, 600),
    (800, 480),
    (1024, 384),
    (1024, 576),
    (1024, 640),
    (960, 480),
    (640, 360),
    (960, 600),
    (864, 432),
    (320, 240),
    (480, 320),
    (640, 480),
    (1280, 720),
];

/// Status-bar heights corresponding to 100%, 125%, 150%, and 200% text scales.
const FONT_SCALE_BAR_HEIGHTS: [u32; 4] = [24, 30, 36, 48];

const SEQUENCES_PER_CELL: usize = 12;
const STEPS_PER_SEQUENCE: usize = 40;

#[derive(Clone, Copy)]
struct SplitMix64(u64);

impl SplitMix64 {
    const fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn range(&mut self, upper: usize) -> usize {
        if upper <= 1 {
            0
        } else {
            (self.next_u64() as usize) % upper
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TrackedKind {
    App,
    ShellBar,
    ShellOverlay,
    Dialog {
        parent: Option<PolicyViewId>,
        root_task: PolicyViewId,
        modal: bool,
    },
    Popup {
        parent: PolicyViewId,
        root: PolicyViewId,
        depth: usize,
    },
}

#[derive(Default, Debug)]
struct MatrixCoverage {
    modal_depth_two: usize,
    modal_depth_exceeded: usize,
    invalid_dialog_parent: usize,
    popup_depth_ge_two: usize,
    popup_max_depth: usize,
    popup_depth_exceeded: usize,
    popup_rejected_unfocused: usize,
    popup_rejected_modal_blocked: usize,
    page_layout_three_or_four_slots: usize,
    dismiss_emitted: usize,
}

#[derive(Clone, Debug)]
struct SceneMirror {
    width: u32,
    height: u32,
    reserved_top: u32,
    kinds: BTreeMap<PolicyViewId, TrackedKind>,
    sessions: BTreeMap<PolicyViewId, PolicySessionId>,
    placements: BTreeMap<PolicyViewId, (PolicyLayer, PolicyRect)>,
    dialog_order: Vec<PolicyViewId>,
    overlay_stack: Vec<PolicyViewId>,
    focused: Option<PolicyViewId>,
    next_view: u64,
}

impl SceneMirror {
    fn new(width: u32, height: u32, reserved_top: u32) -> Self {
        Self {
            width,
            height,
            reserved_top,
            kinds: BTreeMap::new(),
            sessions: BTreeMap::new(),
            placements: BTreeMap::new(),
            dialog_order: Vec::new(),
            overlay_stack: Vec::new(),
            focused: None,
            next_view: 1,
        }
    }

    fn alloc_view(&mut self) -> PolicyViewId {
        let id = PolicyViewId(self.next_view);
        self.next_view += 1;
        id
    }

    fn live_apps(&self) -> Vec<(PolicyViewId, PolicySessionId)> {
        self.kinds
            .iter()
            .filter_map(|(&v, &k)| (k == TrackedKind::App).then_some((v, self.sessions[&v])))
            .collect()
    }

    fn live_dialogs(&self) -> Vec<(PolicyViewId, PolicySessionId)> {
        self.dialog_order
            .iter()
            .copied()
            .filter(|v| matches!(self.kinds.get(v), Some(TrackedKind::Dialog { .. })))
            .map(|v| (v, self.sessions[&v]))
            .collect()
    }

    fn live_views(&self) -> Vec<(PolicyViewId, PolicySessionId, TrackedKind)> {
        self.kinds
            .iter()
            .map(|(&v, &k)| (v, self.sessions[&v], k))
            .collect()
    }

    fn live_popups(&self) -> Vec<PolicyViewId> {
        self.kinds
            .iter()
            .filter_map(|(&v, &k)| matches!(k, TrackedKind::Popup { .. }).then_some(v))
            .collect()
    }

    fn deepest_popup(&self) -> Option<(PolicyViewId, PolicySessionId)> {
        self.kinds
            .iter()
            .filter_map(|(&v, &k)| match k {
                TrackedKind::Popup { depth, .. } => Some((depth, v, self.sessions[&v])),
                _ => None,
            })
            .max_by_key(|&(d, v, _)| (d, v))
            .map(|(_, v, s)| (v, s))
    }

    fn task_root_of(&self, view: PolicyViewId) -> Option<PolicyViewId> {
        match self.kinds.get(&view).copied()? {
            TrackedKind::App => Some(view),
            TrackedKind::Dialog { root_task, .. } => Some(root_task),
            TrackedKind::Popup { root, .. } => self.task_root_of(root),
            TrackedKind::ShellBar | TrackedKind::ShellOverlay => None,
        }
    }

    fn refresh_dialog_roots(&mut self) {
        let ids: Vec<PolicyViewId> = self.dialog_order.clone();
        for id in ids {
            let mut cur = id;
            for _ in 0..=self.dialog_order.len() {
                if let Some(TrackedKind::Dialog {
                    parent: Some(p), ..
                }) = self.kinds.get(&cur).copied()
                {
                    cur = p;
                    continue;
                }
                break;
            }
            if let Some(TrackedKind::Dialog { root_task, .. }) = self.kinds.get_mut(&id) {
                *root_task = cur;
            }
        }
    }

    fn mirror_modal_depth(&self, root_task: PolicyViewId) -> usize {
        self.dialog_order
            .iter()
            .filter(|&&v| {
                matches!(
                    self.kinds.get(&v),
                    Some(TrackedKind::Dialog {
                        root_task: r,
                        modal: true,
                        ..
                    }) if *r == root_task
                )
            })
            .count()
    }

    fn mirror_topmost_modal(&self, root_task: PolicyViewId) -> Option<PolicyViewId> {
        self.dialog_order.iter().rev().copied().find(|&v| {
            matches!(
                self.kinds.get(&v),
                Some(TrackedKind::Dialog {
                    root_task: r,
                    modal: true,
                    ..
                }) if *r == root_task
            )
        })
    }

    fn generate_event(&mut self, rng: &mut SplitMix64, step: usize) -> PolicyEvent {
        let choice = rng.range(100);
        let sessions = [
            PolicySessionId(1),
            PolicySessionId(2),
            PolicySessionId(3),
            PolicySessionId(4),
        ];
        let shell_session = PolicySessionId(99);
        let apps = self.live_apps();
        let dialogs = self.live_dialogs();
        let all_views = self.live_views();
        let popups = self.live_popups();
        let time = MonoTime::from_nanos((step as u64 + 1) * 1_000);
        let usage = HidUsage::new(0x07, 0x29);

        if choice < 18 || (apps.len() < 4 && choice < 28) {
            let sess = sessions[rng.range(sessions.len())];
            let view = self.alloc_view();
            PolicyEvent::ViewCreated {
                session: sess,
                view,
                role: PolicyRole::Application,
            }
        } else if choice < 33 {
            let view = self.alloc_view();
            PolicyEvent::ViewCreated {
                session: shell_session,
                view,
                role: PolicyRole::Shell,
            }
        } else if choice < 39 {
            let view = self.alloc_view();
            let rect = if rng.range(2) == 0 {
                None
            } else {
                let x = rng.range((self.width as usize).saturating_add(40)) as u32;
                let y = rng.range((self.height as usize).saturating_add(40)) as u32;
                let w = (rng.range(300) + 1) as u32;
                let h = (rng.range(200) + 1) as u32;
                Some(PolicyRect::new(x, y, w, h))
            };
            PolicyEvent::ShellOverlayCreated {
                session: shell_session,
                view,
                rect,
            }
        } else if choice < 56 && !all_views.is_empty() {
            // Bias toward chaining off deepest popup or focused view so depths 2..=4
            // and depth-5 rejection occur alongside background/modal-blocked rejections.
            let (parent, sess) = if rng.range(2) == 0
                && let Some((pv, ps)) = self.deepest_popup()
            {
                (pv, ps)
            } else if rng.range(2) == 0
                && let Some(fv) = self.focused
                && let Some(&ps) = self.sessions.get(&fv)
            {
                (fv, ps)
            } else {
                let (pv, ps, _) = all_views[rng.range(all_views.len())];
                (pv, ps)
            };
            let view = self.alloc_view();
            let ax = rng.range((self.width as usize).max(1)) as u32;
            let ay = rng.range((self.height as usize).max(1)) as u32;
            let aw = (rng.range(80) + 1) as u32;
            let ah = (rng.range(40) + 1) as u32;
            let w = (rng.range(260) + 1) as u32;
            let h = (rng.range(180) + 1) as u32;
            PolicyEvent::PopupCreated {
                session: sess,
                view,
                parent,
                anchor: PopupAnchor::new(PolicyRect::new(ax, ay, aw, ah), w, h),
            }
        } else if choice < 60 && !popups.is_empty() {
            let view = popups[rng.range(popups.len())];
            let ax = rng.range((self.width as usize).max(1)) as u32;
            let ay = rng.range((self.height as usize).max(1)) as u32;
            let w = (rng.range(220) + 1) as u32;
            let h = (rng.range(140) + 1) as u32;
            PolicyEvent::PopupRepositioned {
                view,
                anchor: PopupAnchor::new(PolicyRect::new(ax, ay, 24, 16), w, h),
            }
        } else if choice < 74 && !all_views.is_empty() {
            // Mix dialog chains (reaching modal depth 2 and depth-3 rejections),
            // focused app parents, standalone dialogs, and invalid overlay/popup parents.
            let (parent_opt, sess) = if rng.range(10) == 0 {
                (None, sessions[rng.range(sessions.len())])
            } else if rng.range(3) != 0 && !dialogs.is_empty() {
                let (dv, ds) = dialogs[rng.range(dialogs.len())];
                (Some(dv), ds)
            } else if rng.range(2) == 0 && !apps.is_empty() {
                let (av, asess) = apps[rng.range(apps.len())];
                (Some(av), asess)
            } else {
                let (pv, ps, _) = all_views[rng.range(all_views.len())];
                (Some(pv), ps)
            };
            let view = self.alloc_view();
            let modality = if rng.range(4) == 0 {
                DialogModality::Modeless
            } else {
                DialogModality::TaskModal
            };
            let requested_size = if rng.range(2) == 0 {
                None
            } else {
                Some(((rng.range(400) + 1) as u32, (rng.range(300) + 1) as u32))
            };
            PolicyEvent::DialogCreated {
                session: sess,
                view,
                parent: parent_opt,
                modality,
                requested_size,
            }
        } else if choice < 82 {
            if apps.is_empty() || rng.range(5) == 0 {
                PolicyEvent::PageLayoutSet { layout: None }
            } else {
                let split = match rng.range(6) {
                    0 => PageSplit::Single,
                    1 => PageSplit::Horizontal {
                        left_weight: (rng.range(4) + 1) as u16,
                        right_weight: (rng.range(4) + 1) as u16,
                    },
                    2 => PageSplit::Vertical {
                        top_weight: (rng.range(4) + 1) as u16,
                        bottom_weight: (rng.range(4) + 1) as u16,
                    },
                    3 => PageSplit::LeftAndRightStack {
                        left_weight: (rng.range(3) + 1) as u16,
                        right_weight: (rng.range(3) + 1) as u16,
                        right_top_weight: (rng.range(3) + 1) as u16,
                        right_bottom_weight: (rng.range(3) + 1) as u16,
                    },
                    4 => PageSplit::TopAndBottomRow {
                        top_weight: (rng.range(3) + 1) as u16,
                        bottom_weight: (rng.range(3) + 1) as u16,
                        bottom_left_weight: (rng.range(3) + 1) as u16,
                        bottom_right_weight: (rng.range(3) + 1) as u16,
                    },
                    _ => PageSplit::Grid2x2 {
                        left_weight: (rng.range(3) + 1) as u16,
                        right_weight: (rng.range(3) + 1) as u16,
                        top_weight: (rng.range(3) + 1) as u16,
                        bottom_weight: (rng.range(3) + 1) as u16,
                    },
                };
                let mut slots = [None; MAX_PAGE_SLOTS];
                let mut chosen = Vec::new();
                for slot in slots.iter_mut().take(split.slot_count()) {
                    if let Some(&(v, _)) = apps.iter().find(|&&(av, _)| !chosen.contains(&av)) {
                        chosen.push(v);
                        *slot = Some(v);
                    }
                }
                PolicyEvent::PageLayoutSet {
                    layout: Some(PageLayoutSpec::new(split, slots)),
                }
            }
        } else if choice < 86 {
            let target = match rng.range(4) {
                0 => RegionTarget::Next,
                1 => RegionTarget::Prev,
                2 => RegionTarget::Slot(PageSlotId(rng.range(MAX_PAGE_SLOTS) as u8)),
                _ => RegionTarget::Next,
            };
            PolicyEvent::SwitchRegion { target }
        } else if choice < 91 {
            let kind = match rng.range(6) {
                0 => PolicyGlobalKey::Switch,
                1 => PolicyGlobalKey::Back,
                2 => PolicyGlobalKey::BackLongPress,
                3 => PolicyGlobalKey::Home,
                4 => PolicyGlobalKey::RegionNext,
                _ => PolicyGlobalKey::RegionPrev,
            };
            PolicyEvent::GlobalKey { usage, kind, time }
        } else if choice < 93 && !apps.is_empty() {
            let (v, _) = apps[rng.range(apps.len())];
            PolicyEvent::NavigationDepthSet {
                view: v,
                depth: rng.range(4) as u32,
            }
        } else if choice < 95 && !all_views.is_empty() {
            let (v, _, _) = all_views[rng.range(all_views.len())];
            if rng.range(2) == 0 {
                PolicyEvent::ShellActivateView { view: v }
            } else {
                PolicyEvent::FocusTransferred { view: Some(v) }
            }
        } else if choice < 98 && !all_views.is_empty() {
            let (v, s, _) = all_views[rng.range(all_views.len())];
            PolicyEvent::ViewDestroyed {
                session: s,
                view: v,
            }
        } else if choice < 99 {
            let sess = if rng.range(5) == 0 {
                shell_session
            } else {
                sessions[rng.range(sessions.len())]
            };
            PolicyEvent::SessionClosed { session: sess }
        } else {
            let (w, h) = LOGICAL_SCREENS[rng.range(LOGICAL_SCREENS.len())];
            PolicyEvent::OutputConfigured {
                output: PolicyOutputId(0),
                width: w,
                height: h,
            }
        }
    }

    fn apply_and_assert(
        &mut self,
        event: PolicyEvent,
        decisions: &[PolicyDecision],
        policy: &FullscreenPolicy,
        cov: &mut MatrixCoverage,
        ctx: &str,
    ) {
        let mut rejected_reason = None;
        for &d in decisions {
            if let PolicyDecision::Reject { reason, .. } = d {
                rejected_reason = Some(reason);
                match reason {
                    PolicyRejectionReason::ModalDepthExceeded => cov.modal_depth_exceeded += 1,
                    PolicyRejectionReason::InvalidDialogParent => cov.invalid_dialog_parent += 1,
                    PolicyRejectionReason::PopupDepthExceeded => cov.popup_depth_exceeded += 1,
                    PolicyRejectionReason::ParentNotFocused => cov.popup_rejected_unfocused += 1,
                    PolicyRejectionReason::InvalidParent => {
                        if let PolicyEvent::PopupCreated { parent, .. } = event
                            && let Some(task) = self.task_root_of(parent)
                            && self.mirror_topmost_modal(task).is_some()
                        {
                            cov.popup_rejected_modal_blocked += 1;
                        }
                    }
                    _ => {}
                }
            }
        }
        let rejected = rejected_reason.is_some();

        match event {
            PolicyEvent::OutputConfigured {
                output: PolicyOutputId(0),
                width,
                height,
            } => {
                self.width = width;
                self.height = height;
            }
            PolicyEvent::ViewCreated {
                session,
                view,
                role,
            } => {
                if let Entry::Vacant(entry) = self.kinds.entry(view) {
                    let kind = match role {
                        PolicyRole::Application => TrackedKind::App,
                        PolicyRole::Shell => TrackedKind::ShellBar,
                    };
                    entry.insert(kind);
                    self.sessions.insert(view, session);
                }
            }
            PolicyEvent::ShellOverlayCreated { session, view, .. } if !rejected => {
                self.kinds.insert(view, TrackedKind::ShellOverlay);
                self.sessions.insert(view, session);
            }
            PolicyEvent::PopupCreated {
                session,
                view,
                parent,
                ..
            } if !rejected => {
                let (root, depth) = match self.kinds.get(&parent).copied() {
                    Some(TrackedKind::Popup { root, depth, .. }) => (root, depth + 1),
                    _ => (parent, 1),
                };
                assert!(depth <= MAX_POPUP_DEPTH, "{ctx}: popup depth {depth}");
                if depth >= 2 {
                    cov.popup_depth_ge_two += 1;
                }
                if depth == MAX_POPUP_DEPTH {
                    cov.popup_max_depth += 1;
                }
                self.kinds.insert(
                    view,
                    TrackedKind::Popup {
                        parent,
                        root,
                        depth,
                    },
                );
                self.sessions.insert(view, session);
            }
            PolicyEvent::DialogCreated {
                session,
                view,
                parent,
                modality,
                ..
            } if !rejected => {
                let root_task = match parent {
                    Some(p) => match self.kinds.get(&p).copied() {
                        Some(TrackedKind::Dialog { root_task, .. }) => root_task,
                        Some(TrackedKind::App) => p,
                        other => panic!("{ctx}: invalid accepted dialog parent {other:?}"),
                    },
                    None => view,
                };
                self.kinds.insert(
                    view,
                    TrackedKind::Dialog {
                        parent,
                        root_task,
                        modal: modality == DialogModality::TaskModal,
                    },
                );
                self.sessions.insert(view, session);
                self.dialog_order.push(view);
            }
            PolicyEvent::ViewDestroyed { view, .. } => {
                let removed = self.kinds.remove(&view);
                self.sessions.remove(&view);
                self.placements.remove(&view);
                self.overlay_stack.retain(|&v| v != view);
                match removed {
                    Some(TrackedKind::Dialog { parent, .. }) => {
                        self.dialog_order.retain(|&v| v != view);
                        for k in self.kinds.values_mut() {
                            if let TrackedKind::Dialog { parent: p, .. } = k
                                && *p == Some(view)
                            {
                                *p = parent;
                            }
                        }
                        self.refresh_dialog_roots();
                    }
                    Some(TrackedKind::App) => {
                        for k in self.kinds.values_mut() {
                            if let TrackedKind::Dialog { parent: p, .. } = k
                                && *p == Some(view)
                            {
                                *p = None;
                            }
                        }
                        self.refresh_dialog_roots();
                    }
                    _ => {}
                }
            }
            PolicyEvent::SessionClosed { session } => {
                let removed: Vec<PolicyViewId> = self
                    .sessions
                    .iter()
                    .filter_map(|(&v, &s)| (s == session).then_some(v))
                    .collect();
                for v in removed {
                    self.kinds.remove(&v);
                    self.sessions.remove(&v);
                    self.placements.remove(&v);
                    self.dialog_order.retain(|&d| d != v);
                    self.overlay_stack.retain(|&o| o != v);
                }
            }
            _ => {}
        }

        let output_rect = PolicyRect::new(0, 0, self.width, self.height);
        let reserved_strip = if self.reserved_top > 0 {
            let clamped = self.reserved_top.min(self.height.saturating_sub(1));
            (clamped > 0).then_some(PolicyRect::new(0, 0, self.width, clamped))
        } else {
            None
        };

        for &decision in decisions {
            match decision {
                PolicyDecision::Place {
                    view, layer, rect, ..
                } => {
                    // Invariant 1: zero empty rects, zero out-of-bounds.
                    assert!(!rect.is_empty(), "{ctx}: empty rect for {view:?}");
                    assert!(
                        rect.lies_inside_rect(output_rect),
                        "{ctx}: rect {rect:?} outside output {output_rect:?}"
                    );
                    // Never emit Trusted layer placements.
                    assert_ne!(layer, PolicyLayer::Trusted, "{ctx}: placed in Trusted");
                    // Invariant 2: zero intrusion into reserved strip.
                    if let Some(strip) = reserved_strip {
                        assert!(
                            !rect.intersects(strip),
                            "{ctx}: rect {rect:?} intersects reserved strip {strip:?}"
                        );
                    }
                    // Invariant 4 (layer part): dialogs strictly on Application (< Shell/Overlay/Trusted).
                    if let Some(TrackedKind::Dialog { .. }) = self.kinds.get(&view) {
                        assert_eq!(
                            layer,
                            PolicyLayer::Application,
                            "{ctx}: dialog placed on {layer:?}"
                        );
                        assert!(layer < PolicyLayer::Shell);
                        assert!(layer < PolicyLayer::Overlay);
                        assert!(layer < PolicyLayer::Trusted);
                    }
                    if let Some(TrackedKind::Popup { .. }) = self.kinds.get(&view) {
                        assert_eq!(
                            layer,
                            PolicyLayer::Overlay,
                            "{ctx}: popup placed on {layer:?}"
                        );
                    }
                    let prev_layer = self.placements.get(&view).map(|&(l, _)| l);
                    if layer == PolicyLayer::Overlay && prev_layer != Some(PolicyLayer::Overlay) {
                        self.overlay_stack.retain(|&v| v != view);
                        self.overlay_stack.push(view);
                    } else if layer != PolicyLayer::Overlay {
                        self.overlay_stack.retain(|&v| v != view);
                    }
                    self.placements.insert(view, (layer, rect));
                }
                PolicyDecision::Raise { view } => {
                    if self.overlay_stack.contains(&view) {
                        self.overlay_stack.retain(|&v| v != view);
                        self.overlay_stack.push(view);
                    }
                }
                PolicyDecision::SetFocus { view } => {
                    self.focused = view;
                }
                PolicyDecision::Dismiss { view } => {
                    cov.dismiss_emitted += 1;
                    self.kinds.remove(&view);
                    self.sessions.remove(&view);
                    self.placements.remove(&view);
                    self.overlay_stack.retain(|&v| v != view);
                }
                _ => {}
            }
        }

        // Cross-check mirror focus against policy focus.
        assert_eq!(
            self.focused,
            policy.focused_view(),
            "{ctx}: focus mirror diverged"
        );

        // Invariant 3: status bar never overlaps application views, dialogs, or document slots,
        // and declared document slots are pairwise disjoint.
        let shell_rects: Vec<PolicyRect> = self
            .kinds
            .iter()
            .filter_map(|(&v, &k)| {
                (k == TrackedKind::ShellBar)
                    .then(|| self.placements.get(&v).map(|&(_, r)| r))
                    .flatten()
            })
            .collect();
        for (&v, &(layer, rect)) in &self.placements {
            if layer == PolicyLayer::Application {
                for &sb in &shell_rects {
                    assert!(
                        !rect.intersects(sb),
                        "{ctx}: app/dialog {v:?} rect {rect:?} overlaps status bar {sb:?}"
                    );
                }
            }
        }
        if let Some(spec) = policy.page_layout() {
            let slot_rects: Vec<(PolicyViewId, PolicyRect)> = spec.slots[..spec.slot_count()]
                .iter()
                .filter_map(|opt| {
                    let v = (*opt)?;
                    let &(_, r) = self.placements.get(&v)?;
                    Some((v, r))
                })
                .collect();
            if slot_rects.len() >= 3 {
                cov.page_layout_three_or_four_slots += 1;
            }
            for i in 0..slot_rects.len() {
                for j in (i + 1)..slot_rects.len() {
                    assert!(
                        !slot_rects[i].1.intersects(slot_rects[j].1),
                        "{ctx}: page slots {:?} and {:?} overlap",
                        slot_rects[i],
                        slot_rects[j]
                    );
                }
            }
        }

        // Invariant 4 (popup geometry + overlay stacking order):
        // - Every live popup lies inside root and output, direct popup inside parent,
        //   nested popup touches/intersects parent.
        // - Every live ShellOverlay stays strictly above every app/dialog-rooted popup
        //   in Layer::Overlay stacking order.
        for (&v, &kind) in &self.kinds {
            if let TrackedKind::Popup {
                parent,
                root,
                depth,
            } = kind
                && let Some(&(layer, rect)) = self.placements.get(&v)
            {
                assert_eq!(layer, PolicyLayer::Overlay, "{ctx}: popup layer");
                assert!(rect.lies_inside_rect(output_rect), "{ctx}: popup in output");
                if let Some(&(_, root_rect)) = self.placements.get(&root) {
                    assert!(
                        rect.lies_inside_rect(root_rect),
                        "{ctx}: popup {v:?} {rect:?} outside root {root_rect:?}"
                    );
                }
                if let Some(&(_, parent_rect)) = self.placements.get(&parent) {
                    if depth == 1 {
                        assert!(
                            rect.lies_inside_rect(parent_rect),
                            "{ctx}: direct popup {v:?} {rect:?} outside parent {parent_rect:?}"
                        );
                    } else {
                        assert!(
                            rect.touches_or_intersects(parent_rect),
                            "{ctx}: nested popup {v:?} {rect:?} detached from parent {parent_rect:?}"
                        );
                    }
                }
                if self.task_root_of(root).is_some()
                    && let Some(p_pos) = self.overlay_stack.iter().position(|&x| x == v)
                {
                    for (&ov, &okind) in &self.kinds {
                        if okind == TrackedKind::ShellOverlay
                            && let Some(ov_pos) = self.overlay_stack.iter().position(|&x| x == ov)
                        {
                            assert!(
                                ov_pos > p_pos,
                                "{ctx}: app popup {v:?} (pos {p_pos}) rose above shell overlay {ov:?} (pos {ov_pos})"
                            );
                        }
                    }
                }
            }
        }

        // Invariant 5 (independent mirror counts + modal focus isolation):
        // - Mirror independently counts TaskModal dialogs per root_task (<= MAX_MODAL_DEPTH)
        //   and cross-checks policy.modal_depth(v) and policy.active_popup_count().
        // - Whenever a task has a live TaskModal dialog, keyboard focus may never land
        //   on its blocked parent task, a lower dialog, or a popup rooted on a blocked view.
        for &v in self.kinds.keys() {
            let mirror_depth = self.mirror_modal_depth(v);
            assert!(
                mirror_depth <= MAX_MODAL_DEPTH,
                "{ctx}: mirror modal depth {mirror_depth} exceeded for {v:?}"
            );
            assert_eq!(
                policy.modal_depth(v),
                mirror_depth,
                "{ctx}: policy.modal_depth diverged from mirror for {v:?}"
            );
            if mirror_depth == MAX_MODAL_DEPTH {
                cov.modal_depth_two += 1;
            }
        }
        assert_eq!(
            policy.active_popup_count(),
            self.live_popups().len(),
            "{ctx}: policy.active_popup_count diverged from mirror"
        );
        if let Some(fv) = self.focused
            && let Some(task) = self.task_root_of(fv)
            && let Some(top_modal) = self.mirror_topmost_modal(task)
        {
            let on_modal_or_its_popup = fv == top_modal
                || matches!(
                    self.kinds.get(&fv),
                    Some(TrackedKind::Popup { root, .. }) if *root == top_modal
                );
            assert!(
                on_modal_or_its_popup,
                "{ctx}: focus {fv:?} bypassed active topmost task-modal {top_modal:?} of task {task:?}"
            );
        }
    }
}

#[test]
fn screen_size_by_font_scale_matrix_52_cells_24960_steps_invariants_and_determinism() {
    let mut rng = SplitMix64::new(MATRIX_SEED);
    let mut total_cells = 0_usize;
    let mut total_steps = 0_usize;
    let mut cov = MatrixCoverage::default();

    for (size_idx, &(width, height)) in LOGICAL_SCREENS.iter().enumerate() {
        for (scale_idx, &bar_height) in FONT_SCALE_BAR_HEIGHTS.iter().enumerate() {
            let reserved_top = if (size_idx + scale_idx).is_multiple_of(2) {
                0
            } else {
                24
            };
            total_cells += 1;

            for seq_idx in 0..SEQUENCES_PER_CELL {
                let mut mirror = SceneMirror::new(width, height, reserved_top);
                let mut events = Vec::with_capacity(STEPS_PER_SEQUENCE);
                let mut policy_a = FullscreenPolicy::new(width, height)
                    .with_status_bar_height(bar_height)
                    .with_trusted_reserved_height(reserved_top);
                let mut policy_b = FullscreenPolicy::new(width, height)
                    .with_status_bar_height(bar_height)
                    .with_trusted_reserved_height(reserved_top);

                for step_idx in 0..STEPS_PER_SEQUENCE {
                    let event = mirror.generate_event(&mut rng, step_idx);
                    events.push(event);

                    let mut out_a = Vec::new();
                    policy_a.handle(event, &mut out_a);
                    let ctx = format!(
                        "cell({width}x{height}, bar={bar_height}, res={reserved_top}) seq={seq_idx} step={step_idx} ev={event:?}"
                    );
                    mirror.apply_and_assert(event, &out_a, &policy_a, &mut cov, &ctx);

                    // Invariant 6: double-run determinism (exact decision equality per step).
                    let mut out_b = Vec::new();
                    policy_b.handle(event, &mut out_b);
                    assert_eq!(out_a, out_b, "{ctx}: nondeterministic decisions");
                    total_steps += 1;
                }
                assert_eq!(policy_a, policy_b, "final state must match across runs");
                assert_eq!(events.len(), STEPS_PER_SEQUENCE);
            }
        }
    }

    assert_eq!(total_cells, 52);
    assert_eq!(total_steps, 24_960);
    assert!(
        cov.modal_depth_two > 0,
        "coverage missing modal_depth_two: {cov:?}"
    );
    assert!(
        cov.modal_depth_exceeded > 0,
        "coverage missing modal_depth_exceeded: {cov:?}"
    );
    assert!(
        cov.invalid_dialog_parent > 0,
        "coverage missing invalid_dialog_parent: {cov:?}"
    );
    assert!(
        cov.popup_depth_ge_two > 0,
        "coverage missing popup_depth_ge_two: {cov:?}"
    );
    assert!(
        cov.popup_max_depth > 0,
        "coverage missing popup_max_depth: {cov:?}"
    );
    assert!(
        cov.popup_depth_exceeded > 0,
        "coverage missing popup_depth_exceeded: {cov:?}"
    );
    assert!(
        cov.popup_rejected_unfocused > 0,
        "coverage missing popup_rejected_unfocused: {cov:?}"
    );
    assert!(
        cov.popup_rejected_modal_blocked > 0,
        "coverage missing popup_rejected_modal_blocked: {cov:?}"
    );
    assert!(
        cov.page_layout_three_or_four_slots > 0,
        "coverage missing page_layout_three_or_four_slots: {cov:?}"
    );
    assert!(
        cov.dismiss_emitted > 0,
        "coverage missing dismiss_emitted: {cov:?}"
    );
}

#[derive(Clone, Copy)]
struct StandInDialog {
    view: PolicyViewId,
    session: PolicySessionId,
    root: PolicyViewId,
    modality: DialogModality,
    requested: Option<(u32, u32)>,
}

#[derive(Clone, Copy)]
struct StandInPopup {
    view: PolicyViewId,
    parent: PolicyViewId,
    root: PolicyViewId,
    depth: usize,
    rect: Option<PolicyRect>,
}

/// Independent stand-in [`WindowPolicy`] state machine implementing popups,
/// dialogs, Back/Home navigation, modal bounds, overlay ordering, and document
/// page slots without delegating to [`FullscreenPolicy`].
///
/// Pure geometry calculation reuses `kosmo_wm`'s stateless layout functions;
/// the parity test below additionally cross-checks explicit expected rectangles
/// directly so geometry bugs cannot slip past both sides.
struct StandInWindowPolicy {
    output: PolicyOutputId,
    width: u32,
    height: u32,
    bar_height: u32,
    apps: Vec<(PolicyViewId, PolicySessionId)>,
    shells: Vec<(PolicyViewId, PolicySessionId)>,
    overlays: Vec<(PolicyViewId, PolicySessionId, Option<PolicyRect>)>,
    dialogs: Vec<StandInDialog>,
    popups: Vec<StandInPopup>,
    layout: Option<PageLayoutSpec>,
    nav_depth: BTreeMap<PolicyViewId, u32>,
    mru: Vec<PolicyViewId>,
    focused: Option<PolicyViewId>,
    foreground: Option<PolicySessionId>,
}

impl StandInWindowPolicy {
    fn new(width: u32, height: u32) -> Self {
        Self {
            output: PolicyOutputId(0),
            width,
            height,
            bar_height: 24,
            apps: Vec::new(),
            shells: Vec::new(),
            overlays: Vec::new(),
            dialogs: Vec::new(),
            popups: Vec::new(),
            layout: None,
            nav_depth: BTreeMap::new(),
            mru: Vec::new(),
            focused: None,
            foreground: None,
        }
    }

    fn app_rect(&self) -> PolicyRect {
        let bar = if self.shells.is_empty() {
            0
        } else {
            self.bar_height.min(self.height.saturating_sub(1))
        };
        PolicyRect::new(0, bar, self.width, self.height - bar)
    }

    fn rect_of(&self, view: PolicyViewId) -> Option<PolicyRect> {
        if self.shells.iter().any(|&(v, _)| v == view) {
            let bar = self.bar_height.min(self.height.saturating_sub(1));
            return Some(PolicyRect::new(0, 0, self.width, bar.max(1)));
        }
        if let Some(&(_, _, req)) = self.overlays.iter().find(|&&(v, _, _)| v == view) {
            return match req {
                Some(r) if !r.is_empty() => {
                    clamp_to_bounds(r, PolicyRect::new(0, 0, self.width, self.height))
                }
                _ => Some(self.app_rect()),
            };
        }
        if self.apps.iter().any(|&(v, _)| v == view) {
            let app = self.app_rect();
            if let Some(spec) = self.layout
                && let Some(idx) = spec.slots[..spec.slot_count()]
                    .iter()
                    .position(|&s| s == Some(view))
                && let Some((rects, _)) = compute_page_slots(app, spec.split)
            {
                return Some(rects[idx]);
            }
            return Some(app);
        }
        if let Some(d) = self.dialogs.iter().find(|d| d.view == view) {
            let container = self.rect_of(d.root).unwrap_or_else(|| self.app_rect());
            return place_dialog(container, d.requested);
        }
        self.popups
            .iter()
            .find(|p| p.view == view)
            .and_then(|p| p.rect)
    }

    fn task_root(&self, view: PolicyViewId) -> Option<PolicyViewId> {
        if self.apps.iter().any(|&(v, _)| v == view) {
            return Some(view);
        }
        if let Some(d) = self.dialogs.iter().find(|d| d.view == view) {
            return Some(d.root);
        }
        if let Some(p) = self.popups.iter().find(|p| p.view == view) {
            return self.task_root(p.root);
        }
        None
    }

    fn topmost_modal(&self, root: PolicyViewId) -> Option<(PolicyViewId, PolicySessionId)> {
        self.dialogs
            .iter()
            .rev()
            .find(|d| d.root == root && d.modality == DialogModality::TaskModal)
            .map(|d| (d.view, d.session))
    }

    fn dismiss_all(&mut self, out: &mut Vec<PolicyDecision>) {
        let mut items: Vec<(usize, usize, PolicyViewId)> = self
            .popups
            .iter()
            .enumerate()
            .map(|(i, p)| (p.depth, i, p.view))
            .collect();
        items.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
        self.popups.clear();
        for (_, _, v) in items {
            out.push(PolicyDecision::Dismiss { view: v });
        }
    }

    fn focus_app_or_modal(
        &mut self,
        root: PolicyViewId,
        always_fg: bool,
        out: &mut Vec<PolicyDecision>,
    ) {
        let sess = self
            .apps
            .iter()
            .find(|&&(v, _)| v == root)
            .map(|&(_, s)| s)
            .unwrap();
        let (target, tsess, raise_root) = match self.topmost_modal(root) {
            Some((mv, ms)) => (mv, ms, Some(root)),
            None => (root, sess, None),
        };
        if let Some(r) = raise_root {
            self.mru.retain(|&v| v != r);
            self.mru.push(r);
            out.push(PolicyDecision::Raise { view: r });
        }
        self.mru.retain(|&v| v != target);
        self.mru.push(target);
        self.focused = Some(target);
        out.push(PolicyDecision::Raise { view: target });
        out.push(PolicyDecision::SetFocus { view: Some(target) });
        if always_fg || self.foreground != Some(tsess) {
            self.foreground = Some(tsess);
            out.push(PolicyDecision::SetForeground {
                session: Some(tsess),
            });
        }
    }
}

impl WindowPolicy for StandInWindowPolicy {
    fn handle(&mut self, event: PolicyEvent, out: &mut Vec<PolicyDecision>) {
        match event {
            PolicyEvent::ViewCreated {
                session,
                view,
                role: PolicyRole::Application,
            } => {
                self.dismiss_all(out);
                self.apps.push((view, session));
                self.mru.retain(|&v| v != view);
                self.mru.push(view);
                self.focused = Some(view);
                self.foreground = Some(session);
                out.push(PolicyDecision::Place {
                    view,
                    output: self.output,
                    layer: PolicyLayer::Application,
                    rect: self.rect_of(view).unwrap(),
                });
                if self.apps.len() > 1 || !self.dialogs.is_empty() {
                    out.push(PolicyDecision::Raise { view });
                }
                out.push(PolicyDecision::SetFocus { view: Some(view) });
                out.push(PolicyDecision::SetForeground {
                    session: Some(session),
                });
            }
            PolicyEvent::ShellOverlayCreated {
                session,
                view,
                rect,
            } => {
                self.overlays.push((view, session, rect));
                if let Some(r) = self.rect_of(view) {
                    out.push(PolicyDecision::Place {
                        view,
                        output: self.output,
                        layer: PolicyLayer::Overlay,
                        rect: r,
                    });
                }
            }
            PolicyEvent::PopupCreated {
                session,
                view,
                parent,
                anchor,
            } => {
                let (root, depth) = match self.popups.iter().find(|p| p.view == parent) {
                    Some(p) => (p.root, p.depth + 1),
                    None => (parent, 1),
                };
                if depth > MAX_POPUP_DEPTH {
                    out.push(PolicyDecision::Reject {
                        view: Some(view),
                        reason: PolicyRejectionReason::PopupDepthExceeded,
                    });
                    return;
                }
                let parent_task = self.task_root(root);
                if let Some(task) = parent_task {
                    let focused_task = self.focused.and_then(|fv| self.task_root(fv));
                    if focused_task != Some(task) {
                        out.push(PolicyDecision::Reject {
                            view: Some(view),
                            reason: PolicyRejectionReason::ParentNotFocused,
                        });
                        return;
                    }
                    if let Some((modal_v, _)) = self.topmost_modal(task)
                        && parent != modal_v
                        && root != modal_v
                    {
                        out.push(PolicyDecision::Reject {
                            view: Some(view),
                            reason: PolicyRejectionReason::InvalidParent,
                        });
                        return;
                    }
                }
                let pr = self.rect_of(parent).unwrap();
                let rr = self.rect_of(root).unwrap();
                let rect = place_popup(anchor, pr, rr, depth > 1).unwrap();
                self.popups.push(StandInPopup {
                    view,
                    parent,
                    root,
                    depth,
                    rect: Some(rect),
                });
                out.push(PolicyDecision::Place {
                    view,
                    output: self.output,
                    layer: PolicyLayer::Overlay,
                    rect,
                });
                out.push(PolicyDecision::Raise { view });
                if parent_task.is_some() {
                    for &(ov, _, _) in &self.overlays {
                        out.push(PolicyDecision::Raise { view: ov });
                    }
                }
                self.focused = Some(view);
                out.push(PolicyDecision::SetFocus { view: Some(view) });
                if parent_task.is_some() && self.foreground != Some(session) {
                    self.foreground = Some(session);
                    out.push(PolicyDecision::SetForeground {
                        session: Some(session),
                    });
                }
            }
            PolicyEvent::DialogCreated {
                session,
                view,
                parent,
                modality,
                requested_size,
            } => {
                let Some(p) = parent else {
                    return;
                };
                let root = if self.apps.iter().any(|&(v, s)| v == p && s == session) {
                    p
                } else if let Some(d) = self
                    .dialogs
                    .iter()
                    .find(|d| d.view == p && d.session == session)
                {
                    d.root
                } else {
                    out.push(PolicyDecision::Reject {
                        view: Some(view),
                        reason: PolicyRejectionReason::InvalidDialogParent,
                    });
                    return;
                };
                let count = self
                    .dialogs
                    .iter()
                    .filter(|d| d.root == root && d.modality == DialogModality::TaskModal)
                    .count();
                if modality == DialogModality::TaskModal && count >= MAX_MODAL_DEPTH {
                    out.push(PolicyDecision::Reject {
                        view: Some(view),
                        reason: PolicyRejectionReason::ModalDepthExceeded,
                    });
                    return;
                }
                let active_task = self.focused.and_then(|fv| self.task_root(fv));
                let is_bg = active_task.is_some() && active_task != Some(root);
                let rect = place_dialog(self.rect_of(root).unwrap(), requested_size).unwrap();
                self.dialogs.push(StandInDialog {
                    view,
                    session,
                    root,
                    modality,
                    requested: requested_size,
                });
                if is_bg {
                    out.push(PolicyDecision::Place {
                        view,
                        output: self.output,
                        layer: PolicyLayer::Application,
                        rect,
                    });
                    if let Some(fg_task) = active_task {
                        out.push(PolicyDecision::Raise { view: fg_task });
                    }
                    return;
                }
                self.dismiss_all(out);
                self.mru.retain(|&v| v != root && v != view);
                self.mru.push(root);
                self.mru.push(view);
                self.focused = Some(view);
                out.push(PolicyDecision::Place {
                    view,
                    output: self.output,
                    layer: PolicyLayer::Application,
                    rect,
                });
                out.push(PolicyDecision::Raise { view });
                out.push(PolicyDecision::SetFocus { view: Some(view) });
                if self.foreground != Some(session) {
                    self.foreground = Some(session);
                    out.push(PolicyDecision::SetForeground {
                        session: Some(session),
                    });
                }
            }
            PolicyEvent::PageLayoutSet { layout } => {
                self.layout = layout;
                for &(v, _) in &self.apps {
                    out.push(PolicyDecision::Place {
                        view: v,
                        output: self.output,
                        layer: PolicyLayer::Application,
                        rect: self.rect_of(v).unwrap(),
                    });
                }
                for d in &self.dialogs {
                    out.push(PolicyDecision::Place {
                        view: d.view,
                        output: self.output,
                        layer: PolicyLayer::Application,
                        rect: self.rect_of(d.view).unwrap(),
                    });
                }
            }
            PolicyEvent::SwitchRegion {
                target: RegionTarget::Slot(PageSlotId(idx)),
            } => {
                if let Some(spec) = self.layout
                    && let Some(target_app) = spec.slots[usize::from(idx)]
                {
                    self.dismiss_all(out);
                    self.focus_app_or_modal(target_app, false, out);
                }
            }
            PolicyEvent::NavigationDepthSet { view, depth } => {
                if depth == 0 {
                    self.nav_depth.remove(&view);
                } else {
                    self.nav_depth.insert(view, depth);
                }
            }
            PolicyEvent::GlobalKey { kind, .. } => match kind {
                PolicyGlobalKey::Switch => {
                    let cur_root = self.focused.and_then(|fv| self.task_root(fv));
                    let idx = cur_root
                        .and_then(|r| self.apps.iter().position(|&(v, _)| v == r))
                        .unwrap_or(self.apps.len() - 1);
                    let next = self.apps[(idx + 1) % self.apps.len()].0;
                    self.dismiss_all(out);
                    self.focus_app_or_modal(next, true, out);
                }
                PolicyGlobalKey::Back => {
                    if let Some(pop) = self.popups.pop() {
                        out.push(PolicyDecision::Dismiss { view: pop.view });
                        self.focus_app_or_modal(pop.parent, false, out);
                    } else if let Some(fv) = self.focused
                        && let Some(&d) = self.nav_depth.get(&fv)
                        && d > 0
                    {
                        if d == 1 {
                            self.nav_depth.remove(&fv);
                        } else {
                            self.nav_depth.insert(fv, d - 1);
                        }
                        out.push(PolicyDecision::Navigate {
                            action: NavigationAction::NavigateBack { focused: fv },
                        });
                    } else {
                        out.push(PolicyDecision::Navigate {
                            action: NavigationAction::ReturnHome,
                        });
                    }
                }
                PolicyGlobalKey::BackLongPress => {
                    let had_pop = self
                        .focused
                        .is_some_and(|fv| self.popups.iter().any(|p| p.view == fv));
                    let parent = self.popups.last().map(|p| p.parent);
                    self.dismiss_all(out);
                    if had_pop && let Some(p) = parent {
                        self.focus_app_or_modal(p, false, out);
                    }
                    out.push(PolicyDecision::Navigate {
                        action: NavigationAction::ReturnHome,
                    });
                }
                _ => {}
            },
            _ => {}
        }
    }
}

#[test]
fn stand_in_window_policy_matches_fullscreen_policy_decisions() {
    let mut reference = FullscreenPolicy::new(800, 480);
    let mut stand_in = StandInWindowPolicy::new(800, 480);

    let (s1, s2, s_shell) = (PolicySessionId(1), PolicySessionId(2), PolicySessionId(9));
    let (a1, a2, ov) = (PolicyViewId(10), PolicyViewId(20), PolicyViewId(25));
    let (d1, d2, d3, d_bad) = (
        PolicyViewId(30),
        PolicyViewId(31),
        PolicyViewId(32),
        PolicyViewId(33),
    );
    let (p1, p2, p_blocked, p_bg) = (
        PolicyViewId(40),
        PolicyViewId(41),
        PolicyViewId(42),
        PolicyViewId(43),
    );
    let usage = HidUsage::new(0x07, 0x29);

    let script = [
        PolicyEvent::ViewCreated {
            session: s1,
            view: a1,
            role: PolicyRole::Application,
        },
        PolicyEvent::ViewCreated {
            session: s2,
            view: a2,
            role: PolicyRole::Application,
        },
        PolicyEvent::ShellOverlayCreated {
            session: s_shell,
            view: ov,
            rect: Some(PolicyRect::new(20, 20, 120, 60)),
        },
        // Dialog parented to shell overlay is rejected identically.
        PolicyEvent::DialogCreated {
            session: s_shell,
            view: d_bad,
            parent: Some(ov),
            modality: DialogModality::TaskModal,
            requested_size: Some((100, 60)),
        },
        PolicyEvent::PageLayoutSet {
            layout: Some(PageLayoutSpec::new(
                PageSplit::Horizontal {
                    left_weight: 1,
                    right_weight: 1,
                },
                [Some(a1), Some(a2), None, None],
            )),
        },
        // Background popup on unfocused a1 is rejected identically.
        PolicyEvent::PopupCreated {
            session: s1,
            view: p_bg,
            parent: a1,
            anchor: PopupAnchor::new(PolicyRect::new(10, 10, 20, 20), 80, 40),
        },
        // Switch focus to slot 0 (a1), then stack modal dialogs up to depth 2 and reject 3.
        PolicyEvent::SwitchRegion {
            target: RegionTarget::Slot(PageSlotId(0)),
        },
        PolicyEvent::DialogCreated {
            session: s1,
            view: d1,
            parent: Some(a1),
            modality: DialogModality::TaskModal,
            requested_size: Some((200, 120)),
        },
        // Popup on blocked parent a1 while d1 is modal is rejected identically.
        PolicyEvent::PopupCreated {
            session: s1,
            view: p_blocked,
            parent: a1,
            anchor: PopupAnchor::new(PolicyRect::new(10, 10, 20, 20), 80, 40),
        },
        PolicyEvent::DialogCreated {
            session: s1,
            view: d2,
            parent: Some(d1),
            modality: DialogModality::TaskModal,
            requested_size: Some((160, 100)),
        },
        // 3rd modal exceeds bound -> rejected identically.
        PolicyEvent::DialogCreated {
            session: s1,
            view: d3,
            parent: Some(d2),
            modality: DialogModality::TaskModal,
            requested_size: Some((120, 80)),
        },
        // Switch away to slot 1 (a2), open popup on a2 (overlay raised above popup),
        // then Back -> dismiss -> NavigateBack -> ReturnHome.
        PolicyEvent::SwitchRegion {
            target: RegionTarget::Slot(PageSlotId(1)),
        },
        PolicyEvent::NavigationDepthSet { view: a2, depth: 1 },
        PolicyEvent::PopupCreated {
            session: s2,
            view: p1,
            parent: a2,
            anchor: PopupAnchor::new(PolicyRect::new(10, 10, 20, 20), 100, 60),
        },
        PolicyEvent::GlobalKey {
            usage,
            kind: PolicyGlobalKey::Back,
            time: MonoTime::from_nanos(100),
        },
        PolicyEvent::GlobalKey {
            usage,
            kind: PolicyGlobalKey::Back,
            time: MonoTime::from_nanos(200),
        },
        PolicyEvent::GlobalKey {
            usage,
            kind: PolicyGlobalKey::Back,
            time: MonoTime::from_nanos(300),
        },
        // Open another popup and test long-press Back escape hatch to Home.
        PolicyEvent::PopupCreated {
            session: s2,
            view: p2,
            parent: a2,
            anchor: PopupAnchor::new(PolicyRect::new(15, 15, 20, 20), 90, 50),
        },
        PolicyEvent::GlobalKey {
            usage,
            kind: PolicyGlobalKey::BackLongPress,
            time: MonoTime::from_nanos(350),
        },
        // Switch back to a1 -> focuses its topmost modal dialog d2.
        PolicyEvent::GlobalKey {
            usage,
            kind: PolicyGlobalKey::Switch,
            time: MonoTime::from_nanos(400),
        },
    ];

    let mut observed_places = BTreeMap::new();
    for (idx, event) in script.into_iter().enumerate() {
        let mut ref_out = Vec::new();
        let mut stand_in_out = Vec::new();
        reference.handle(event, &mut ref_out);
        stand_in.handle(event, &mut stand_in_out);
        assert_eq!(
            ref_out, stand_in_out,
            "step {idx} ({event:?}) decision mismatch between FullscreenPolicy and StandInWindowPolicy"
        );
        for d in &ref_out {
            if let PolicyDecision::Place { view, rect, .. } = *d {
                observed_places.insert(view, rect);
            }
        }
    }

    // Independent geometry cross-check against hand-calculated expected rects.
    assert_eq!(observed_places[&a1], PolicyRect::new(0, 0, 400, 480));
    assert_eq!(observed_places[&a2], PolicyRect::new(400, 0, 400, 480));
    assert_eq!(observed_places[&ov], PolicyRect::new(20, 20, 120, 60));
    assert_eq!(observed_places[&d1], PolicyRect::new(100, 180, 200, 120));
    assert_eq!(observed_places[&d2], PolicyRect::new(120, 190, 160, 100));
    assert_eq!(observed_places[&p1], PolicyRect::new(410, 30, 100, 60));
}
