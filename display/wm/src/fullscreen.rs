//! Fullscreen-first window and focus policy with popups, dialogs, keyboard
//! navigation, and document-declared page layouts.

use alloc::collections::BTreeMap;

use crate::{
    DialogModality, MAX_MODAL_DEPTH, MAX_POPUP_DEPTH, NavigationAction, PageLayoutSpec,
    PolicyDecision, PolicyEvent, PolicyGlobalKey, PolicyLayer, PolicyOutputId, PolicyRect,
    PolicyRejectionReason, PolicyRole, PolicySessionId, PolicyViewId, PopupAnchor, RegionTarget,
    WindowPolicy, clamp_to_bounds, compute_page_slots, place_dialog, place_popup,
};

/// Default top status-bar height in pixels reserved when a shell view is present.
pub const DEFAULT_STATUS_BAR_HEIGHT: u32 = 24;

/// Default height in pixels of the server-owned top trusted indicator strip
/// when enabled via [`FullscreenPolicy::with_trusted_reserved_height`].
pub const DEFAULT_TRUSTED_BAR_HEIGHT: u32 = 24;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ShellOverlayEntry {
    view: PolicyViewId,
    session: PolicySessionId,
    requested: Option<PolicyRect>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DialogEntry {
    view: PolicyViewId,
    session: PolicySessionId,
    parent: Option<PolicyViewId>,
    root_task: PolicyViewId,
    modality: DialogModality,
    requested_size: Option<(u32, u32)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PopupEntry {
    view: PolicyViewId,
    session: PolicySessionId,
    parent: PolicyViewId,
    root: PolicyViewId,
    depth: usize,
    anchor: PopupAnchor,
    rect: Option<PolicyRect>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ViewKindTag {
    Application,
    Shell,
    ShellOverlay,
    Dialog,
    Popup,
}

/// Fullscreen-first [`WindowPolicy`] supporting shell chrome, anchored popups,
/// modeless and task-modal dialogs, Back/Home navigation, and document-declared
/// multi-region page layouts.
///
/// When `reserved_top` is non-zero, the server reserves `(0, 0, width, reserved_top)`
/// for trusted presentation; shell, overlay, dialog, popup, and application
/// placements stay strictly below `y = reserved_top` and never intersect the
/// reserved strip.
///
/// When no shell status-bar views exist, top-level application views occupy the
/// full remaining area `(0, reserved_top, width, height - reserved_top)`. When
/// at least one shell status-bar view exists and the effective status-bar height
/// is non-zero, status-bar shell views occupy `(0, reserved_top, width, bar_h)`
/// on [`PolicyLayer::Shell`] and application views occupy
/// `(0, reserved_top + bar_h, width, height - reserved_top - bar_h)` on
/// [`PolicyLayer::Application`]. Shell views and shell overlays never steal
/// keyboard focus on creation or change foreground session ownership; when
/// keyboard focus is explicitly transferred to a shell overlay, the prior
/// application or dialog opener is remembered and restored once the overlay
/// closes or loses focus.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FullscreenPolicy {
    output: PolicyOutputId,
    width: u32,
    height: u32,
    secondary_outputs: BTreeMap<PolicyOutputId, (u32, u32)>,
    view_outputs: BTreeMap<PolicyViewId, PolicyOutputId>,
    reserved_top: u32,
    status_bar_height: u32,
    app_views: Vec<(PolicyViewId, PolicySessionId)>,
    shell_views: Vec<(PolicyViewId, PolicySessionId)>,
    removed_shell_views: Vec<PolicyViewId>,
    shell_overlays: Vec<ShellOverlayEntry>,
    dialogs: Vec<DialogEntry>,
    popups: Vec<PopupEntry>,
    page_layout: Option<PageLayoutSpec>,
    nav_depths: BTreeMap<PolicyViewId, u32>,
    mru: Vec<PolicyViewId>,
    focused: Option<PolicyViewId>,
    pre_shell_overlay_focus: Option<PolicyViewId>,
    foreground: Option<PolicySessionId>,
}

impl FullscreenPolicy {
    /// Creates a [`FullscreenPolicy`] targeting output `0` at `width x height`
    /// with [`DEFAULT_STATUS_BAR_HEIGHT`] and `reserved_top = 0`.
    pub const fn new(width: u32, height: u32) -> Self {
        Self::with_output(PolicyOutputId(0), width, height)
    }

    /// Creates a [`FullscreenPolicy`] targeting `output` at `width x height`
    /// with [`DEFAULT_STATUS_BAR_HEIGHT`] and `reserved_top = 0`.
    pub const fn with_output(output: PolicyOutputId, width: u32, height: u32) -> Self {
        Self {
            output,
            width,
            height,
            secondary_outputs: BTreeMap::new(),
            view_outputs: BTreeMap::new(),
            reserved_top: 0,
            status_bar_height: DEFAULT_STATUS_BAR_HEIGHT,
            app_views: Vec::new(),
            shell_views: Vec::new(),
            removed_shell_views: Vec::new(),
            shell_overlays: Vec::new(),
            dialogs: Vec::new(),
            popups: Vec::new(),
            page_layout: None,
            nav_depths: BTreeMap::new(),
            mru: Vec::new(),
            focused: None,
            pre_shell_overlay_focus: None,
            foreground: None,
        }
    }

    /// Overrides the reserved top status-bar height used when shell views exist.
    pub const fn with_status_bar_height(mut self, height: u32) -> Self {
        self.status_bar_height = height;
        self
    }

    /// Sets the top strip height reserved by the server for trusted
    /// presentation so shell and application views are placed below it.
    pub const fn with_trusted_reserved_height(mut self, height: u32) -> Self {
        self.reserved_top = height;
        self
    }

    /// Returns the currently focused view tracked by the policy.
    pub const fn focused_view(&self) -> Option<PolicyViewId> {
        self.focused
    }

    /// Returns the current foreground session tracked by the policy.
    pub const fn foreground_session(&self) -> Option<PolicySessionId> {
        self.foreground
    }

    /// Returns the configured top status-bar height.
    pub const fn status_bar_height(&self) -> u32 {
        self.status_bar_height
    }

    /// Returns the configured server-reserved trusted-strip height.
    pub const fn trusted_reserved_height(&self) -> u32 {
        self.reserved_top
    }

    /// Returns the current `(width, height)` of the primary tracked output.
    pub const fn output_size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Returns the configured `(width, height)` of `output` when live and valid.
    pub fn output_dimensions(&self, output: PolicyOutputId) -> Option<(u32, u32)> {
        if output == self.output {
            self.has_valid_output().then_some((self.width, self.height))
        } else {
            self.secondary_outputs.get(&output).copied()
        }
    }

    /// Returns all currently known live output identifiers in ascending order.
    pub fn live_outputs(&self) -> Vec<PolicyOutputId> {
        let mut ids = Vec::with_capacity(1 + self.secondary_outputs.len());
        ids.push(self.output);
        ids.extend(self.secondary_outputs.keys().copied());
        ids.sort();
        ids
    }

    /// Returns the currently assigned logical output of `view`, if `view` is known.
    pub fn view_output(&self, view: PolicyViewId) -> Option<PolicyOutputId> {
        self.is_known_view(view)
            .then(|| self.assigned_output_of(view))
    }

    /// Returns the current live task-modal dialog count for `root_task` (`0..=MAX_MODAL_DEPTH`).
    pub fn modal_depth(&self, root_task: PolicyViewId) -> usize {
        self.dialogs
            .iter()
            .filter(|d| d.root_task == root_task && d.modality == DialogModality::TaskModal)
            .count()
    }

    /// Returns the number of currently open transient popup views.
    pub fn active_popup_count(&self) -> usize {
        self.popups.len()
    }

    /// Returns the active document-declared page layout, if any.
    pub const fn page_layout(&self) -> Option<PageLayoutSpec> {
        self.page_layout
    }

    /// Returns the current computed rectangle for `view` when its assigned output is valid.
    pub fn view_rect(&self, view: PolicyViewId) -> Option<PolicyRect> {
        let out = self.assigned_output_of(view);
        let (w, h) = self.output_dimensions(out)?;
        if self.shell_views.iter().any(|&(v, _)| v == view) {
            return Some(self.shell_rect_for(w, h));
        }
        if let Some(overlay) = self.shell_overlays.iter().find(|o| o.view == view) {
            return self.overlay_rect(overlay);
        }
        if self.app_views.iter().any(|&(v, _)| v == view) {
            return Some(self.app_view_rect(view));
        }
        if let Some(dialog) = self.dialogs.iter().find(|d| d.view == view) {
            return self.dialog_rect(dialog);
        }
        if let Some(popup) = self.popups.iter().find(|p| p.view == view) {
            return popup.rect;
        }
        None
    }

    const fn has_valid_output(&self) -> bool {
        self.width > 0 && self.height > 0
    }

    fn assigned_output_of(&self, view: PolicyViewId) -> PolicyOutputId {
        self.view_outputs.get(&view).copied().unwrap_or(self.output)
    }

    fn set_assigned_output(&mut self, view: PolicyViewId, output: PolicyOutputId) {
        if output == self.output {
            self.view_outputs.remove(&view);
        } else {
            self.view_outputs.insert(view, output);
        }
    }

    const fn clamped_reserved_top_for(&self, height: u32) -> u32 {
        let max_reserved = height.saturating_sub(1);
        if self.reserved_top < max_reserved {
            self.reserved_top
        } else {
            max_reserved
        }
    }

    const fn available_height_for(&self, height: u32) -> u32 {
        height.saturating_sub(self.clamped_reserved_top_for(height))
    }

    const fn clamped_bar_height_for(&self, height: u32) -> u32 {
        let max_bar = self.available_height_for(height).saturating_sub(1);
        if self.status_bar_height < max_bar {
            self.status_bar_height
        } else {
            max_bar
        }
    }

    const fn clamped_bar_height(&self) -> u32 {
        self.clamped_bar_height_for(self.height)
    }

    const fn safe_output_rect_for(&self, width: u32, height: u32) -> PolicyRect {
        let top = self.clamped_reserved_top_for(height);
        PolicyRect::new(0, top, width, height.saturating_sub(top))
    }

    const fn shell_rect_for(&self, width: u32, height: u32) -> PolicyRect {
        let top = self.clamped_reserved_top_for(height);
        let avail_h = height.saturating_sub(top);
        let bar_h = self.clamped_bar_height_for(height);
        if bar_h > 0 {
            PolicyRect::new(0, top, width, bar_h)
        } else {
            PolicyRect::new(0, top, width, avail_h)
        }
    }

    fn has_shell_view_on(&self, output: PolicyOutputId) -> bool {
        self.shell_views
            .iter()
            .any(|&(v, _)| self.assigned_output_of(v) == output)
    }

    fn app_rect_for(&self, output: PolicyOutputId, width: u32, height: u32) -> PolicyRect {
        let top = self.clamped_reserved_top_for(height);
        let avail_h = height.saturating_sub(top);
        if !self.has_shell_view_on(output) {
            return PolicyRect::new(0, top, width, avail_h);
        }
        let bar_h = self.clamped_bar_height_for(height);
        if bar_h > 0 {
            PolicyRect::new(0, top + bar_h, width, avail_h - bar_h)
        } else {
            PolicyRect::new(0, top, width, avail_h)
        }
    }

    fn app_rect(&self) -> PolicyRect {
        self.app_rect_for(self.output, self.width, self.height)
    }

    fn overlay_rect(&self, entry: &ShellOverlayEntry) -> Option<PolicyRect> {
        let out = self.assigned_output_of(entry.view);
        let (w, h) = self.output_dimensions(out)?;
        match entry.requested {
            Some(r) if !r.is_empty() => clamp_to_bounds(r, self.safe_output_rect_for(w, h)),
            _ => Some(self.app_rect_for(out, w, h)),
        }
    }

    fn app_view_rect(&self, view: PolicyViewId) -> PolicyRect {
        let out = self.assigned_output_of(view);
        let (w, h) = self
            .output_dimensions(out)
            .unwrap_or((self.width, self.height));
        let app = self.app_rect_for(out, w, h);
        if out == self.output
            && let Some(spec) = self.page_layout
        {
            let count = spec.slot_count();
            if let Some(slot_idx) = spec.slots[..count]
                .iter()
                .position(|&slot| slot == Some(view))
                && let Some((rects, _)) = compute_page_slots(app, spec.split)
            {
                return rects[slot_idx];
            }
        }
        app
    }

    fn task_container_rect(&self, root_task: PolicyViewId) -> PolicyRect {
        if self.app_views.iter().any(|&(v, _)| v == root_task) {
            self.app_view_rect(root_task)
        } else {
            let out = self.assigned_output_of(root_task);
            let (w, h) = self
                .output_dimensions(out)
                .unwrap_or((self.width, self.height));
            self.app_rect_for(out, w, h)
        }
    }

    fn dialog_rect(&self, entry: &DialogEntry) -> Option<PolicyRect> {
        let out = self.assigned_output_of(entry.view);
        let _ = self.output_dimensions(out)?;
        let container = self.task_container_rect(entry.root_task);
        place_dialog(container, entry.requested_size)
    }

    fn place_decision(
        &self,
        view: PolicyViewId,
        layer: PolicyLayer,
        rect: PolicyRect,
    ) -> PolicyDecision {
        PolicyDecision::Place {
            view,
            output: self.assigned_output_of(view),
            layer,
            rect,
        }
    }

    fn replace_views_on_output(
        &mut self,
        output: PolicyOutputId,
        include_all_overlays: bool,
        out: &mut Vec<PolicyDecision>,
    ) {
        let Some((w, h)) = self.output_dimensions(output) else {
            return;
        };
        let shell_rect = self.shell_rect_for(w, h);
        let shell_views: Vec<PolicyViewId> = self
            .shell_views
            .iter()
            .filter_map(|&(v, _)| (self.assigned_output_of(v) == output).then_some(v))
            .collect();
        for sv in shell_views {
            out.push(self.place_decision(sv, PolicyLayer::Shell, shell_rect));
        }
        self.replace_app_area_dependents_on_output(output, include_all_overlays, out);
    }

    fn replace_app_area_dependents_on_output(
        &mut self,
        output: PolicyOutputId,
        include_all_overlays: bool,
        out: &mut Vec<PolicyDecision>,
    ) {
        let Some((w, h)) = self.output_dimensions(output) else {
            return;
        };
        if output == self.output
            && let Some(spec) = self.page_layout
            && compute_page_slots(self.app_rect_for(output, w, h), spec.split).is_none()
        {
            self.page_layout = None;
        }
        let app_views: Vec<PolicyViewId> = self
            .app_views
            .iter()
            .filter_map(|&(v, _)| (self.assigned_output_of(v) == output).then_some(v))
            .collect();
        for app_view in app_views {
            let rect = self.app_view_rect(app_view);
            out.push(self.place_decision(app_view, PolicyLayer::Application, rect));
        }
        let overlays: Vec<ShellOverlayEntry> = self
            .shell_overlays
            .iter()
            .copied()
            .filter(|o| self.assigned_output_of(o.view) == output)
            .collect();
        for overlay in &overlays {
            if (include_all_overlays || overlay.requested.is_none())
                && let Some(rect) = self.overlay_rect(overlay)
            {
                out.push(self.place_decision(overlay.view, PolicyLayer::Overlay, rect));
            }
        }
        let dialogs: Vec<DialogEntry> = self
            .dialogs
            .iter()
            .copied()
            .filter(|d| self.assigned_output_of(d.view) == output)
            .collect();
        for dlg in &dialogs {
            if let Some(rect) = self.dialog_rect(dlg) {
                out.push(self.place_decision(dlg.view, PolicyLayer::Application, rect));
            }
        }
        self.recompute_and_place_popups_on_output(output, out);
        if self.popups.iter().any(|p| {
            self.assigned_output_of(p.view) == output && self.task_root_of(p.root).is_some()
        }) {
            for ov in &overlays {
                out.push(PolicyDecision::Raise { view: ov.view });
            }
        }
    }

    fn recompute_and_place_popups_on_output(
        &mut self,
        output: PolicyOutputId,
        out: &mut Vec<PolicyDecision>,
    ) {
        if self.output_dimensions(output).is_none() {
            return;
        }
        for depth in 1..=MAX_POPUP_DEPTH {
            let indices: Vec<usize> = self
                .popups
                .iter()
                .enumerate()
                .filter(|(_, p)| p.depth == depth && self.assigned_output_of(p.view) == output)
                .map(|(i, _)| i)
                .collect();
            for idx in indices {
                let p = self.popups[idx];
                let Some(parent_rect) = self.view_rect(p.parent) else {
                    continue;
                };
                let Some(root_rect) = self.view_rect(p.root) else {
                    continue;
                };
                let require_touch = p.depth > 1;
                if let Some(rect) = place_popup(p.anchor, parent_rect, root_rect, require_touch) {
                    self.popups[idx].rect = Some(rect);
                    out.push(self.place_decision(p.view, PolicyLayer::Overlay, rect));
                }
            }
        }
    }

    fn view_kind_and_session(&self, view: PolicyViewId) -> Option<(ViewKindTag, PolicySessionId)> {
        if let Some(&(_, s)) = self.app_views.iter().find(|&&(v, _)| v == view) {
            return Some((ViewKindTag::Application, s));
        }
        if let Some(&(_, s)) = self.shell_views.iter().find(|&&(v, _)| v == view) {
            return Some((ViewKindTag::Shell, s));
        }
        if let Some(o) = self.shell_overlays.iter().find(|o| o.view == view) {
            return Some((ViewKindTag::ShellOverlay, o.session));
        }
        if let Some(d) = self.dialogs.iter().find(|d| d.view == view) {
            return Some((ViewKindTag::Dialog, d.session));
        }
        if let Some(p) = self.popups.iter().find(|p| p.view == view) {
            return Some((ViewKindTag::Popup, p.session));
        }
        None
    }

    fn is_known_view(&self, view: PolicyViewId) -> bool {
        self.view_kind_and_session(view).is_some()
    }

    fn is_shell_overlay(&self, view: PolicyViewId) -> bool {
        self.shell_overlays.iter().any(|o| o.view == view)
    }

    fn is_shell_overlay_or_overlay_popup(&self, view: PolicyViewId) -> bool {
        self.is_shell_overlay(view)
            || self
                .popups
                .iter()
                .find(|p| p.view == view)
                .is_some_and(|p| self.is_shell_overlay(p.root))
    }

    fn focused_is_shell_overlay(&self) -> bool {
        self.focused
            .is_some_and(|fv| self.is_shell_overlay_or_overlay_popup(fv))
    }

    fn raise_focused_shell_overlay_chain(&self, out: &mut Vec<PolicyDecision>) {
        if !self.has_valid_output() {
            return;
        }
        if let Some(fv) = self
            .focused
            .filter(|&fv| self.is_shell_overlay_or_overlay_popup(fv))
        {
            for v in self.popup_chain_inclusive(fv).into_iter().rev() {
                out.push(PolicyDecision::Raise { view: v });
            }
        }
    }

    fn active_app_context_view(&self) -> Option<PolicyViewId> {
        if self.focused_is_shell_overlay() {
            self.pre_shell_overlay_focus
                .and_then(|v| self.effective_focus_for_view(v))
                .map(|(v, _, _)| v)
        } else {
            self.focused
        }
    }

    fn focus_and_raise_task_group(
        &mut self,
        target: (PolicyViewId, PolicySessionId, Option<PolicyViewId>),
        out: &mut Vec<PolicyDecision>,
    ) {
        let (fb_view, fb_sess, raise_root) = target;
        if let Some(root) = raise_root {
            self.touch_mru(root);
        }
        self.touch_mru(fb_view);
        self.focused = Some(fb_view);
        if self.has_valid_output() {
            let group_root = raise_root
                .or_else(|| self.task_root_of(fb_view))
                .unwrap_or(fb_view);
            self.raise_task_group(group_root, out);
            if fb_view != group_root && out.last() != Some(&PolicyDecision::Raise { view: fb_view })
            {
                out.push(PolicyDecision::Raise { view: fb_view });
            }
        }
        out.push(PolicyDecision::SetFocus {
            view: Some(fb_view),
        });
        if self.foreground != Some(fb_sess) {
            self.foreground = Some(fb_sess);
            out.push(PolicyDecision::SetForeground {
                session: Some(fb_sess),
            });
        }
    }

    fn restore_shell_overlay_focus(&mut self, out: &mut Vec<PolicyDecision>) {
        let target = self
            .pre_shell_overlay_focus
            .take()
            .and_then(|v| self.effective_focus_for_view(v))
            .or_else(|| self.fallback_focus_target());
        self.pre_shell_overlay_focus = None;
        match target {
            Some(resolved) => self.focus_and_raise_task_group(resolved, out),
            None => self.apply_focus_target(None, false, out),
        }
    }

    fn session_has_app_or_dialog(&self, session: PolicySessionId) -> bool {
        self.app_views.iter().any(|&(_, s)| s == session)
            || self.dialogs.iter().any(|d| d.session == session)
    }

    fn touch_mru(&mut self, view: PolicyViewId) {
        self.mru.retain(|&v| v != view);
        self.mru.push(view);
    }

    fn task_root_of(&self, view: PolicyViewId) -> Option<PolicyViewId> {
        if self.app_views.iter().any(|&(v, _)| v == view) {
            return Some(view);
        }
        if let Some(d) = self.dialogs.iter().find(|d| d.view == view) {
            return Some(d.root_task);
        }
        if let Some(p) = self.popups.iter().find(|p| p.view == view) {
            return self.task_root_of(p.root);
        }
        None
    }

    fn topmost_modal_for_task(
        &self,
        root_task: PolicyViewId,
    ) -> Option<(PolicyViewId, PolicySessionId)> {
        self.dialogs
            .iter()
            .rev()
            .find(|d| d.root_task == root_task && d.modality == DialogModality::TaskModal)
            .map(|d| (d.view, d.session))
    }

    /// Resolves the effective focus target for a live application or dialog view:
    /// if its owning task has an open task-modal dialog, focus is redirected to
    /// that task's topmost modal dialog rather than returning to a blocked parent.
    fn effective_focus_for_view(
        &self,
        view: PolicyViewId,
    ) -> Option<(PolicyViewId, PolicySessionId, Option<PolicyViewId>)> {
        if let Some(&(_, sess)) = self.app_views.iter().find(|&&(v, _)| v == view) {
            if let Some((modal_v, modal_s)) = self.topmost_modal_for_task(view) {
                return Some((modal_v, modal_s, Some(view)));
            }
            return Some((view, sess, None));
        }
        if let Some(dlg) = self.dialogs.iter().find(|d| d.view == view) {
            let root = dlg.root_task;
            let raise_root = self
                .app_views
                .iter()
                .any(|&(v, _)| v == root)
                .then_some(root);
            if let Some((modal_v, modal_s)) = self.topmost_modal_for_task(root) {
                return Some((modal_v, modal_s, raise_root));
            }
            return Some((dlg.view, dlg.session, raise_root));
        }
        None
    }

    fn fallback_focus_target(
        &self,
    ) -> Option<(PolicyViewId, PolicySessionId, Option<PolicyViewId>)> {
        for &view in self.mru.iter().rev() {
            if let Some(resolved) = self.effective_focus_for_view(view) {
                return Some(resolved);
            }
        }
        if let Some(&(view, _)) = self.app_views.last()
            && let Some(resolved) = self.effective_focus_for_view(view)
        {
            return Some(resolved);
        }
        if let Some(dlg) = self.dialogs.last()
            && let Some(resolved) = self.effective_focus_for_view(dlg.view)
        {
            return Some(resolved);
        }
        None
    }

    fn apply_focus_target(
        &mut self,
        target: Option<(PolicyViewId, PolicySessionId, Option<PolicyViewId>)>,
        always_emit_foreground: bool,
        out: &mut Vec<PolicyDecision>,
    ) {
        self.pre_shell_overlay_focus = None;
        match target {
            Some((fb_view, fb_sess, raise_root)) => {
                if let Some(root) = raise_root {
                    self.touch_mru(root);
                }
                self.touch_mru(fb_view);
                self.focused = Some(fb_view);
                if self.has_valid_output() {
                    if let Some(root) = raise_root
                        && root != fb_view
                    {
                        out.push(PolicyDecision::Raise { view: root });
                    }
                    out.push(PolicyDecision::Raise { view: fb_view });
                }
                out.push(PolicyDecision::SetFocus {
                    view: Some(fb_view),
                });
                if always_emit_foreground || self.foreground != Some(fb_sess) {
                    self.foreground = Some(fb_sess);
                    out.push(PolicyDecision::SetForeground {
                        session: Some(fb_sess),
                    });
                }
            }
            None => {
                self.focused = None;
                out.push(PolicyDecision::SetFocus { view: None });
                if self.foreground.is_some() {
                    self.foreground = None;
                    out.push(PolicyDecision::SetForeground { session: None });
                }
            }
        }
    }

    /// Walks from `start` up through parent popups to the non-popup root,
    /// returning `[start, parent, ..., root]` (bounded defensively).
    fn popup_chain_inclusive(&self, start: PolicyViewId) -> Vec<PolicyViewId> {
        let mut chain = Vec::new();
        let mut cur = start;
        for _ in 0..=(MAX_POPUP_DEPTH + 1) {
            chain.push(cur);
            if let Some(p) = self.popups.iter().find(|p| p.view == cur) {
                cur = p.parent;
            } else {
                break;
            }
        }
        chain
    }

    fn is_popup_descendant_of(&self, popup: &PopupEntry, ancestor: PolicyViewId) -> bool {
        let mut cur = popup.parent;
        for _ in 0..=MAX_POPUP_DEPTH {
            if cur == ancestor {
                return true;
            }
            if let Some(parent_popup) = self.popups.iter().find(|p| p.view == cur) {
                cur = parent_popup.parent;
            } else {
                break;
            }
        }
        false
    }

    /// Dismisses every popup matching `predicate` in deepest-first (then newest-first)
    /// order, returning the dismissed popup IDs.
    fn dismiss_popups_where(
        &mut self,
        predicate: impl Fn(&Self, &PopupEntry) -> bool,
        out: &mut Vec<PolicyDecision>,
    ) -> Vec<PolicyViewId> {
        let mut victims: Vec<(usize, usize, PolicyViewId)> = self
            .popups
            .iter()
            .enumerate()
            .filter(|(_, p)| predicate(self, p))
            .map(|(idx, p)| (p.depth, idx, p.view))
            .collect();
        if victims.is_empty() {
            return Vec::new();
        }
        victims.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
        let dismissed: Vec<PolicyViewId> = victims.into_iter().map(|(_, _, v)| v).collect();
        self.popups.retain(|p| !dismissed.contains(&p.view));
        for &v in &dismissed {
            self.view_outputs.remove(&v);
            out.push(PolicyDecision::Dismiss { view: v });
        }
        dismissed
    }

    fn dismiss_all_popups(&mut self, out: &mut Vec<PolicyDecision>) -> Vec<PolicyViewId> {
        self.dismiss_popups_where(|_, _| true, out)
    }

    fn raise_shell_overlays_above_app_popups(&self, out: &mut Vec<PolicyDecision>) {
        if !self.has_valid_output() {
            return;
        }
        for ov in &self.shell_overlays {
            out.push(PolicyDecision::Raise { view: ov.view });
        }
    }

    /// Returns the currently active application or standalone-dialog task:
    /// prefers `task_root_of(focused)`, falling back to the most recent MRU
    /// task of `self.foreground` (or overall MRU) when focus is on a shell
    /// popup or cleared.
    fn foreground_task(&self) -> Option<PolicyViewId> {
        if let Some(task) = self.focused.and_then(|fv| self.task_root_of(fv)) {
            return Some(task);
        }
        if let Some(fg_sess) = self.foreground {
            for &v in self.mru.iter().rev() {
                if let Some(root) = self.task_root_of(v)
                    && self
                        .view_kind_and_session(root)
                        .is_some_and(|(_, s)| s == fg_sess)
                {
                    return Some(root);
                }
            }
        }
        self.mru.iter().rev().find_map(|&v| self.task_root_of(v))
    }

    /// Raises every `PolicyLayer::Application` view belonging to `root_task`
    /// in relative order: the root top-level application view (if any) followed
    /// by all dialogs with `root_task` in creation order (covering standalone
    /// dialogs as well).
    fn raise_task_group(&self, root_task: PolicyViewId, out: &mut Vec<PolicyDecision>) {
        if !self.has_valid_output() {
            return;
        }
        if self.app_views.iter().any(|&(v, _)| v == root_task) {
            out.push(PolicyDecision::Raise { view: root_task });
        }
        for dlg in &self.dialogs {
            if dlg.root_task == root_task {
                out.push(PolicyDecision::Raise { view: dlg.view });
            }
        }
    }

    fn restore_focus_from_ancestors(
        &mut self,
        ancestors: &[PolicyViewId],
        out: &mut Vec<PolicyDecision>,
    ) {
        for &anc in ancestors {
            if let Some(popup) = self.popups.iter().find(|p| p.view == anc).copied() {
                self.focused = Some(popup.view);
                let app_rooted = self.task_root_of(popup.root).is_some();
                if self.has_valid_output() {
                    out.push(PolicyDecision::Raise { view: popup.view });
                    if app_rooted {
                        self.raise_shell_overlays_above_app_popups(out);
                    }
                }
                out.push(PolicyDecision::SetFocus {
                    view: Some(popup.view),
                });
                if app_rooted && self.foreground != Some(popup.session) {
                    self.foreground = Some(popup.session);
                    out.push(PolicyDecision::SetForeground {
                        session: Some(popup.session),
                    });
                }
                return;
            }
            if self.is_shell_overlay(anc) {
                self.focused = Some(anc);
                if self.has_valid_output() {
                    out.push(PolicyDecision::Raise { view: anc });
                }
                out.push(PolicyDecision::SetFocus { view: Some(anc) });
                return;
            }
            if let Some(resolved) = self.effective_focus_for_view(anc) {
                self.apply_focus_target(Some(resolved), false, out);
                return;
            }
        }
        let fallback = self.fallback_focus_target();
        self.apply_focus_target(fallback, false, out);
    }

    fn refresh_dialog_roots(&mut self) {
        let len = self.dialogs.len();
        for idx in 0..len {
            let mut cur = self.dialogs[idx].view;
            for _ in 0..=len {
                if let Some(d) = self.dialogs.iter().find(|d| d.view == cur)
                    && let Some(p) = d.parent
                {
                    cur = p;
                    continue;
                }
                break;
            }
            self.dialogs[idx].root_task = cur;
        }
    }

    /// Re-places any dialogs whose container rect changed after re-rooting and
    /// re-clamps their descendant popups so policy geometry stays aligned with
    /// emitted placements.
    fn replace_rerooted_dialogs(
        &mut self,
        before_rects: &[(PolicyViewId, Option<PolicyRect>)],
        out: &mut Vec<PolicyDecision>,
    ) {
        if !self.has_valid_output() {
            return;
        }
        let dialogs = self.dialogs.clone();
        for dlg in &dialogs {
            let old = before_rects
                .iter()
                .find(|&&(v, _)| v == dlg.view)
                .and_then(|&(_, r)| r);
            let new = self.dialog_rect(dlg);
            if new != old
                && let Some(rect) = new
            {
                out.push(self.place_decision(dlg.view, PolicyLayer::Application, rect));
                self.recompute_and_place_popups(Some(dlg.view), out);
            }
        }
    }

    fn clear_view_from_page_layout(&mut self, view: PolicyViewId) {
        if let Some(spec) = &mut self.page_layout {
            for slot in &mut spec.slots {
                if *slot == Some(view) {
                    *slot = None;
                }
            }
        }
    }

    fn recompute_and_place_popups(
        &mut self,
        filter_root_or_parent: Option<PolicyViewId>,
        out: &mut Vec<PolicyDecision>,
    ) {
        if !self.has_valid_output() {
            return;
        }
        for depth in 1..=MAX_POPUP_DEPTH {
            let indices: Vec<usize> = self
                .popups
                .iter()
                .enumerate()
                .filter(|(_, p)| {
                    p.depth == depth
                        && filter_root_or_parent
                            .is_none_or(|anc| p.view == anc || self.is_popup_descendant_of(p, anc))
                })
                .map(|(i, _)| i)
                .collect();
            for idx in indices {
                let p = self.popups[idx];
                let Some(parent_rect) = self.view_rect(p.parent) else {
                    continue;
                };
                let Some(root_rect) = self.view_rect(p.root) else {
                    continue;
                };
                let require_touch = p.depth > 1;
                if let Some(rect) = place_popup(p.anchor, parent_rect, root_rect, require_touch) {
                    self.popups[idx].rect = Some(rect);
                    out.push(self.place_decision(p.view, PolicyLayer::Overlay, rect));
                }
            }
        }
    }

    fn replace_app_area_dependents(
        &mut self,
        include_all_overlays: bool,
        out: &mut Vec<PolicyDecision>,
    ) {
        if !self.has_valid_output() {
            return;
        }
        // If the current application area became too small to split without
        // overlapping slots, fall back cleanly to single-area fullscreen layout.
        if let Some(spec) = self.page_layout
            && compute_page_slots(self.app_rect(), spec.split).is_none()
        {
            self.page_layout = None;
        }
        let app_views: Vec<PolicyViewId> = self.app_views.iter().map(|&(v, _)| v).collect();
        for app_view in app_views {
            let rect = self.app_view_rect(app_view);
            out.push(self.place_decision(app_view, PolicyLayer::Application, rect));
        }
        let overlays: Vec<ShellOverlayEntry> = self.shell_overlays.clone();
        for overlay in &overlays {
            if (include_all_overlays || overlay.requested.is_none())
                && let Some(rect) = self.overlay_rect(overlay)
            {
                out.push(self.place_decision(overlay.view, PolicyLayer::Overlay, rect));
            }
        }
        let dialogs: Vec<DialogEntry> = self.dialogs.clone();
        for dlg in &dialogs {
            if let Some(rect) = self.dialog_rect(dlg) {
                out.push(self.place_decision(dlg.view, PolicyLayer::Application, rect));
            }
        }
        self.recompute_and_place_popups(None, out);
        if self
            .popups
            .iter()
            .any(|p| self.task_root_of(p.root).is_some())
        {
            self.raise_shell_overlays_above_app_popups(out);
        }
    }

    fn validate_page_layout(&self, spec: &PageLayoutSpec) -> Result<(), Option<PolicyViewId>> {
        if !spec.split.has_valid_weights() {
            return Err(None);
        }
        if self.has_valid_output() && compute_page_slots(self.app_rect(), spec.split).is_none() {
            return Err(None);
        }
        let count = spec.slot_count();
        for &trailing in &spec.slots[count..] {
            if trailing.is_some() {
                return Err(trailing);
            }
        }
        for i in 0..count {
            if let Some(v) = spec.slots[i] {
                if !self.app_views.iter().any(|&(av, _)| av == v) {
                    return Err(Some(v));
                }
                for &other in &spec.slots[(i + 1)..count] {
                    if other == Some(v) {
                        return Err(Some(v));
                    }
                }
            }
        }
        Ok(())
    }

    fn handle_switch_region(&mut self, target: RegionTarget, out: &mut Vec<PolicyDecision>) {
        let Some(spec) = self.page_layout else {
            return;
        };
        let count = spec.slot_count();
        let occupied: Vec<(usize, PolicyViewId)> = spec.slots[..count]
            .iter()
            .enumerate()
            .filter_map(|(i, slot)| slot.map(|v| (i, v)))
            .collect();
        if occupied.is_empty() {
            return;
        }
        let current_task = self
            .active_app_context_view()
            .and_then(|fv| self.task_root_of(fv));
        let chosen_app = match target {
            RegionTarget::Slot(slot_id) => {
                let idx = usize::from(slot_id.0);
                if idx >= count {
                    return;
                }
                let Some(v) = spec.slots[idx] else {
                    return;
                };
                v
            }
            RegionTarget::Next => {
                if let Some(pos) =
                    current_task.and_then(|ct| occupied.iter().position(|&(_, v)| v == ct))
                {
                    if occupied.len() <= 1 {
                        return;
                    }
                    occupied[(pos + 1) % occupied.len()].1
                } else {
                    occupied[0].1
                }
            }
            RegionTarget::Prev => {
                if let Some(pos) =
                    current_task.and_then(|ct| occupied.iter().position(|&(_, v)| v == ct))
                {
                    if occupied.len() <= 1 {
                        return;
                    }
                    occupied[(pos + occupied.len() - 1) % occupied.len()].1
                } else {
                    occupied[occupied.len() - 1].1
                }
            }
        };
        let Some(resolved) = self.effective_focus_for_view(chosen_app) else {
            return;
        };
        if self.focused == Some(resolved.0) && self.popups.is_empty() {
            return;
        }
        self.dismiss_all_popups(out);
        self.apply_focus_target(Some(resolved), false, out);
    }

    fn top_level_tasks(&self) -> Vec<PolicyViewId> {
        let mut tasks: Vec<PolicyViewId> = self.app_views.iter().map(|&(v, _)| v).collect();
        for dlg in &self.dialogs {
            if dlg.parent.is_none() {
                tasks.push(dlg.view);
            }
        }
        tasks
    }
}

impl WindowPolicy for FullscreenPolicy {
    fn handle(&mut self, event: PolicyEvent, out: &mut Vec<PolicyDecision>) {
        if !matches!(event, PolicyEvent::FocusHolderLost { .. }) {
            self.removed_shell_views.clear();
        }
        match event {
            PolicyEvent::OutputConfigured {
                output,
                width,
                height,
            } => {
                if output != self.output {
                    if width == 0 || height == 0 {
                        return;
                    }
                    let existed = self
                        .secondary_outputs
                        .insert(output, (width, height))
                        .is_some();
                    if existed {
                        self.replace_views_on_output(output, true, out);
                    }
                    return;
                }
                let was_valid = self.has_valid_output();
                self.width = width;
                self.height = height;
                if !self.has_valid_output() {
                    return;
                }
                self.replace_views_on_output(self.output, true, out);
                if !was_valid
                    && (self.app_views.len() > 1
                        || !self.dialogs.is_empty()
                        || !self.popups.is_empty()
                        || self.shell_overlays.len() > 1)
                    && let Some(focused) = self.focused
                {
                    if let Some(dlg) = self.dialogs.iter().find(|d| d.view == focused)
                        && self.app_views.iter().any(|&(v, _)| v == dlg.root_task)
                    {
                        out.push(PolicyDecision::Raise {
                            view: dlg.root_task,
                        });
                    }
                    out.push(PolicyDecision::Raise { view: focused });
                    if let Some(p) = self.popups.iter().find(|p| p.view == focused)
                        && self.task_root_of(p.root).is_some()
                    {
                        self.raise_shell_overlays_above_app_popups(out);
                    }
                }
            }
            PolicyEvent::OutputRemoved { output } => {
                let known = output == self.output || self.secondary_outputs.contains_key(&output);
                if !known || self.secondary_outputs.is_empty() {
                    return;
                }

                // Determine destination before mutating `self.output` or `self.secondary_outputs`:
                // prefer the lowest surviving output with valid non-zero dimensions, falling back
                // to the lowest surviving output ID if all remaining outputs are currently 0x0.
                let surviving: Vec<PolicyOutputId> = self
                    .live_outputs()
                    .into_iter()
                    .filter(|&id| id != output)
                    .collect();
                let Some(&dest) = surviving
                    .iter()
                    .find(|&&id| self.output_dimensions(id).is_some())
                    .or_else(|| surviving.first())
                else {
                    return;
                };

                // 1. Capture migration membership and dismiss popups BEFORE promoting `self.output`,
                // so views defaulting to a removed primary output are still matched cleanly.
                let saved_popup_ancestors = self
                    .focused
                    .filter(|&fv| {
                        self.popups.iter().any(|p| {
                            p.view == fv
                                && (self.assigned_output_of(p.view) == output
                                    || self.assigned_output_of(p.parent) == output
                                    || self.assigned_output_of(p.root) == output)
                        })
                    })
                    .map(|fv| {
                        let mut chain = self.popup_chain_inclusive(fv);
                        if !chain.is_empty() {
                            chain.remove(0);
                        }
                        chain
                    });
                let dismissed_popups = self.dismiss_popups_where(
                    |pol, p| {
                        pol.assigned_output_of(p.view) == output
                            || pol.assigned_output_of(p.parent) == output
                            || pol.assigned_output_of(p.root) == output
                    },
                    out,
                );
                let focus_was_dismissed_popup = self
                    .focused
                    .is_some_and(|fv| dismissed_popups.contains(&fv));

                let migrated_shells: Vec<PolicyViewId> = self
                    .shell_views
                    .iter()
                    .filter_map(|&(v, _)| (self.assigned_output_of(v) == output).then_some(v))
                    .collect();
                let migrated_apps: Vec<PolicyViewId> = self
                    .app_views
                    .iter()
                    .filter_map(|&(v, _)| (self.assigned_output_of(v) == output).then_some(v))
                    .collect();
                let migrated_dialogs: Vec<PolicyViewId> = self
                    .dialogs
                    .iter()
                    .filter_map(|d| {
                        (self.assigned_output_of(d.view) == output
                            || self.assigned_output_of(d.root_task) == output)
                            .then_some(d.view)
                    })
                    .collect();
                let migrated_overlays: Vec<PolicyViewId> = self
                    .shell_overlays
                    .iter()
                    .filter_map(|o| (self.assigned_output_of(o.view) == output).then_some(o.view))
                    .collect();
                let dest_had_shell = self.has_shell_view_on(dest);

                // 2. Remove `output` and promote `dest` to primary if the old primary was removed.
                if output == self.output {
                    let Some((nw, nh)) = self.secondary_outputs.remove(&dest) else {
                        return;
                    };
                    self.output = dest;
                    self.width = nw;
                    self.height = nh;
                    self.view_outputs.retain(|_, out_id| *out_id != dest);
                } else {
                    self.secondary_outputs.remove(&output);
                }

                // Reassign all migrated views to `dest` unconditionally (even if `dest` is 0x0)
                // so no view retains a stale reference to the removed output.
                for &v in &migrated_shells {
                    self.set_assigned_output(v, dest);
                }
                for &v in &migrated_apps {
                    self.set_assigned_output(v, dest);
                }
                for &v in &migrated_dialogs {
                    self.set_assigned_output(v, dest);
                }
                for &v in &migrated_overlays {
                    self.set_assigned_output(v, dest);
                }
                // Drop any lingering stale map entries pointing to `output`.
                self.view_outputs.retain(|_, out_id| *out_id != output);

                let Some((dest_w, dest_h)) = self.output_dimensions(dest) else {
                    if focus_was_dismissed_popup {
                        let ancestors = saved_popup_ancestors.unwrap_or_default();
                        self.restore_focus_from_ancestors(&ancestors, out);
                    }
                    return;
                };

                // If `dest` gained its first shell view, existing app-area views on `dest`
                // must also shift below the status bar.
                let bar_gained_on_dest = !dest_had_shell
                    && !migrated_shells.is_empty()
                    && self.clamped_bar_height_for(dest_h) > 0;

                // 3. Emit placements preserving relative order and clamping strictly to `dest` safe area.
                let dest_shell_rect = self.shell_rect_for(dest_w, dest_h);
                for &sv in &migrated_shells {
                    out.push(self.place_decision(sv, PolicyLayer::Shell, dest_shell_rect));
                }

                if bar_gained_on_dest {
                    self.replace_app_area_dependents_on_output(dest, true, out);
                } else {
                    if dest == self.output
                        && let Some(spec) = self.page_layout
                        && compute_page_slots(self.app_rect_for(dest, dest_w, dest_h), spec.split)
                            .is_none()
                    {
                        self.page_layout = None;
                    }
                    for &av in &migrated_apps {
                        let rect = self.app_view_rect(av);
                        out.push(self.place_decision(av, PolicyLayer::Application, rect));
                    }
                    for &dv in &migrated_dialogs {
                        if let Some(dlg) = self.dialogs.iter().find(|d| d.view == dv).copied()
                            && let Some(rect) = self.dialog_rect(&dlg)
                        {
                            out.push(self.place_decision(dv, PolicyLayer::Application, rect));
                        }
                    }
                    for &ov in &migrated_overlays {
                        if let Some(entry) =
                            self.shell_overlays.iter().find(|o| o.view == ov).copied()
                            && let Some(rect) = self.overlay_rect(&entry)
                        {
                            out.push(self.place_decision(ov, PolicyLayer::Overlay, rect));
                        }
                    }
                }

                // 4. Preserve focus and stacking order on `dest`.
                if focus_was_dismissed_popup {
                    let ancestors = saved_popup_ancestors.unwrap_or_default();
                    self.restore_focus_from_ancestors(&ancestors, out);
                } else if let Some(fv) = self.focused {
                    if self.is_shell_overlay_or_overlay_popup(fv) {
                        self.raise_focused_shell_overlay_chain(out);
                    } else if let Some(group_root) = self.task_root_of(fv)
                        && self.assigned_output_of(group_root) == dest
                    {
                        self.raise_task_group(group_root, out);
                        if fv != group_root
                            && out.last() != Some(&PolicyDecision::Raise { view: fv })
                        {
                            out.push(PolicyDecision::Raise { view: fv });
                        }
                    }
                }
            }
            PolicyEvent::ViewOutputChanged { view, output } => {
                let Some((kind, _)) = self.view_kind_and_session(view) else {
                    return;
                };
                let Some((w, h)) = self.output_dimensions(output) else {
                    return;
                };
                let old_output = self.assigned_output_of(view);
                if old_output == output {
                    return;
                }
                match kind {
                    ViewKindTag::Shell => {
                        let old_had_shell = self.has_shell_view_on(old_output);
                        let new_had_shell = self.has_shell_view_on(output);
                        self.set_assigned_output(view, output);
                        let shell_rect = self.shell_rect_for(w, h);
                        out.push(self.place_decision(view, PolicyLayer::Shell, shell_rect));
                        if old_had_shell && !self.has_shell_view_on(old_output) {
                            self.replace_app_area_dependents_on_output(old_output, false, out);
                        }
                        if !new_had_shell && self.clamped_bar_height_for(h) > 0 {
                            self.replace_app_area_dependents_on_output(output, false, out);
                        }
                    }
                    ViewKindTag::Application => {
                        self.set_assigned_output(view, output);
                        let rect = self.app_view_rect(view);
                        out.push(self.place_decision(view, PolicyLayer::Application, rect));
                        let child_dialogs: Vec<DialogEntry> = self
                            .dialogs
                            .iter()
                            .copied()
                            .filter(|d| d.root_task == view)
                            .collect();
                        for dlg in &child_dialogs {
                            self.set_assigned_output(dlg.view, output);
                            if let Some(drect) = self.dialog_rect(dlg) {
                                out.push(self.place_decision(
                                    dlg.view,
                                    PolicyLayer::Application,
                                    drect,
                                ));
                            }
                        }
                        let child_popups: Vec<PolicyViewId> = self
                            .popups
                            .iter()
                            .filter_map(|p| {
                                (p.root == view
                                    || p.parent == view
                                    || child_dialogs.iter().any(|d| d.view == p.root))
                                .then_some(p.view)
                            })
                            .collect();
                        for pv in child_popups {
                            self.set_assigned_output(pv, output);
                        }
                        self.recompute_and_place_popups_on_output(output, out);
                    }
                    ViewKindTag::Dialog => {
                        let Some(dlg) = self.dialogs.iter().find(|d| d.view == view).copied()
                        else {
                            return;
                        };
                        // Parented dialogs stay bound to their root task's output.
                        if dlg.parent.is_some() {
                            return;
                        }
                        self.set_assigned_output(view, output);
                        if let Some(rect) = self.dialog_rect(&dlg) {
                            out.push(self.place_decision(view, PolicyLayer::Application, rect));
                        }
                        let child_dialogs: Vec<DialogEntry> = self
                            .dialogs
                            .iter()
                            .copied()
                            .filter(|d| d.view != view && d.root_task == view)
                            .collect();
                        for child in &child_dialogs {
                            self.set_assigned_output(child.view, output);
                            if let Some(drect) = self.dialog_rect(child) {
                                out.push(self.place_decision(
                                    child.view,
                                    PolicyLayer::Application,
                                    drect,
                                ));
                            }
                        }
                        let child_popups: Vec<PolicyViewId> = self
                            .popups
                            .iter()
                            .filter_map(|p| {
                                (p.root == view
                                    || p.parent == view
                                    || child_dialogs.iter().any(|d| d.view == p.root))
                                .then_some(p.view)
                            })
                            .collect();
                        for pv in child_popups {
                            self.set_assigned_output(pv, output);
                        }
                        self.recompute_and_place_popups_on_output(output, out);
                    }
                    ViewKindTag::ShellOverlay => {
                        self.set_assigned_output(view, output);
                        if let Some(entry) =
                            self.shell_overlays.iter().find(|o| o.view == view).copied()
                            && let Some(rect) = self.overlay_rect(&entry)
                        {
                            out.push(self.place_decision(view, PolicyLayer::Overlay, rect));
                        }
                        let child_popups: Vec<PolicyViewId> = self
                            .popups
                            .iter()
                            .filter_map(|p| (p.root == view || p.parent == view).then_some(p.view))
                            .collect();
                        for pv in child_popups {
                            self.set_assigned_output(pv, output);
                        }
                        self.recompute_and_place_popups_on_output(output, out);
                    }
                    ViewKindTag::Popup => {}
                }
            }
            PolicyEvent::ViewCreated {
                session,
                view,
                role,
            } => match role {
                PolicyRole::Shell => {
                    if self.app_views.iter().any(|&(v, _)| v == view)
                        || self.dialogs.iter().any(|d| d.view == view)
                        || self.popups.iter().any(|p| p.view == view)
                        || self.shell_overlays.iter().any(|o| o.view == view)
                    {
                        return;
                    }
                    let had_shell = !self.shell_views.is_empty();
                    self.shell_views.retain(|&(v, _)| v != view);
                    self.shell_views.push((view, session));
                    if !self.has_valid_output() {
                        return;
                    }
                    let shell_rect = self.shell_rect_for(self.width, self.height);
                    out.push(self.place_decision(view, PolicyLayer::Shell, shell_rect));
                    if !had_shell && self.clamped_bar_height() > 0 {
                        self.replace_app_area_dependents(false, out);
                    }
                }
                PolicyRole::Application => {
                    if self.shell_views.iter().any(|&(v, _)| v == view)
                        || self.dialogs.iter().any(|d| d.view == view)
                        || self.popups.iter().any(|p| p.view == view)
                        || self.shell_overlays.iter().any(|o| o.view == view)
                    {
                        return;
                    }
                    if self.focused_is_shell_overlay() {
                        self.app_views.retain(|&(v, _)| v != view);
                        self.app_views.push((view, session));
                        self.touch_mru(view);
                        self.pre_shell_overlay_focus = Some(view);
                        if self.has_valid_output() {
                            let rect = self.app_view_rect(view);
                            out.push(self.place_decision(view, PolicyLayer::Application, rect));
                            self.raise_focused_shell_overlay_chain(out);
                        }
                        return;
                    }
                    self.dismiss_all_popups(out);
                    self.pre_shell_overlay_focus = None;
                    self.app_views.retain(|&(v, _)| v != view);
                    self.app_views.push((view, session));
                    self.touch_mru(view);
                    self.focused = Some(view);
                    self.foreground = Some(session);
                    if self.has_valid_output() {
                        let rect = self.app_view_rect(view);
                        out.push(self.place_decision(view, PolicyLayer::Application, rect));
                        if self.app_views.len() > 1 || !self.dialogs.is_empty() {
                            out.push(PolicyDecision::Raise { view });
                        }
                    }
                    out.push(PolicyDecision::SetFocus { view: Some(view) });
                    out.push(PolicyDecision::SetForeground {
                        session: Some(session),
                    });
                }
            },
            PolicyEvent::PopupCreated {
                session,
                view,
                parent,
                anchor,
            } => {
                if self.is_known_view(view) {
                    out.push(PolicyDecision::Reject {
                        view: Some(view),
                        reason: PolicyRejectionReason::DuplicateView,
                    });
                    return;
                }
                if anchor.width == 0 || anchor.height == 0 {
                    out.push(PolicyDecision::Reject {
                        view: Some(view),
                        reason: PolicyRejectionReason::EmptyPopupSize,
                    });
                    return;
                }
                let Some((parent_kind, parent_session)) = self.view_kind_and_session(parent) else {
                    out.push(PolicyDecision::Reject {
                        view: Some(view),
                        reason: PolicyRejectionReason::InvalidParent,
                    });
                    return;
                };
                if parent_session != session {
                    out.push(PolicyDecision::Reject {
                        view: Some(view),
                        reason: PolicyRejectionReason::InvalidParent,
                    });
                    return;
                }
                let (root, depth) = if parent_kind == ViewKindTag::Popup {
                    let Some(parent_popup) = self.popups.iter().find(|p| p.view == parent) else {
                        out.push(PolicyDecision::Reject {
                            view: Some(view),
                            reason: PolicyRejectionReason::InvalidParent,
                        });
                        return;
                    };
                    let next_depth = parent_popup.depth + 1;
                    if next_depth > MAX_POPUP_DEPTH {
                        out.push(PolicyDecision::Reject {
                            view: Some(view),
                            reason: PolicyRejectionReason::PopupDepthExceeded,
                        });
                        return;
                    }
                    (parent_popup.root, next_depth)
                } else {
                    (parent, 1)
                };

                let parent_task = self.task_root_of(root);
                if let Some(task) = parent_task {
                    // Reject popups spawned from an unfocused background task.
                    let focused_task = self.focused.and_then(|fv| self.task_root_of(fv));
                    if focused_task != Some(task) {
                        out.push(PolicyDecision::Reject {
                            view: Some(view),
                            reason: PolicyRejectionReason::ParentNotFocused,
                        });
                        return;
                    }
                    // Reject popups anchored to a parent blocked by a task-modal dialog.
                    if let Some((modal_v, _)) = self.topmost_modal_for_task(task)
                        && parent != modal_v
                        && !(parent_kind == ViewKindTag::Popup && root == modal_v)
                    {
                        out.push(PolicyDecision::Reject {
                            view: Some(view),
                            reason: PolicyRejectionReason::InvalidParent,
                        });
                        return;
                    }
                }

                // Dismiss any existing popups outside this popup's ancestor chain.
                let keep = self.popup_chain_inclusive(parent);
                self.dismiss_popups_where(|_, p| !keep.contains(&p.view), out);

                let parent_output = self.assigned_output_of(parent);
                self.set_assigned_output(view, parent_output);
                let placed_rect = if self.output_dimensions(parent_output).is_some() {
                    match (self.view_rect(parent), self.view_rect(root)) {
                        (Some(parent_rect), Some(root_rect)) => {
                            place_popup(anchor, parent_rect, root_rect, depth > 1)
                        }
                        _ => None,
                    }
                } else {
                    None
                };

                self.popups.push(PopupEntry {
                    view,
                    session,
                    parent,
                    root,
                    depth,
                    anchor,
                    rect: placed_rect,
                });

                if let Some(rect) = placed_rect {
                    out.push(self.place_decision(view, PolicyLayer::Overlay, rect));
                    out.push(PolicyDecision::Raise { view });
                    if parent_task.is_some() {
                        self.raise_shell_overlays_above_app_popups(out);
                    }
                }
                if !self.is_shell_overlay(root) {
                    self.pre_shell_overlay_focus = None;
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
            PolicyEvent::PopupRepositioned { view, anchor } => {
                let Some(idx) = self.popups.iter().position(|p| p.view == view) else {
                    return;
                };
                if anchor.width == 0 || anchor.height == 0 {
                    out.push(PolicyDecision::Reject {
                        view: Some(view),
                        reason: PolicyRejectionReason::EmptyPopupSize,
                    });
                    return;
                }
                self.popups[idx].anchor = anchor;
                self.recompute_and_place_popups(Some(view), out);
            }
            PolicyEvent::DialogCreated {
                session,
                view,
                parent,
                modality,
                requested_size,
            } => {
                if self.is_known_view(view) {
                    out.push(PolicyDecision::Reject {
                        view: Some(view),
                        reason: PolicyRejectionReason::DuplicateView,
                    });
                    return;
                }
                let root_task = match parent {
                    Some(parent_view) => {
                        let Some((parent_kind, parent_session)) =
                            self.view_kind_and_session(parent_view)
                        else {
                            out.push(PolicyDecision::Reject {
                                view: Some(view),
                                reason: PolicyRejectionReason::InvalidDialogParent,
                            });
                            return;
                        };
                        if parent_session != session
                            || !matches!(
                                parent_kind,
                                ViewKindTag::Application | ViewKindTag::Dialog
                            )
                        {
                            out.push(PolicyDecision::Reject {
                                view: Some(view),
                                reason: PolicyRejectionReason::InvalidDialogParent,
                            });
                            return;
                        }
                        self.task_root_of(parent_view).unwrap_or(parent_view)
                    }
                    None => view,
                };
                if modality == DialogModality::TaskModal
                    && self.modal_depth(root_task) >= MAX_MODAL_DEPTH
                {
                    out.push(PolicyDecision::Reject {
                        view: Some(view),
                        reason: PolicyRejectionReason::ModalDepthExceeded,
                    });
                    return;
                }

                let focused_task = self.focused.and_then(|fv| self.task_root_of(fv));
                let fg_task = self.foreground_task();
                let shell_overlay_focused = self.focused_is_shell_overlay();
                let is_background_dialog =
                    shell_overlay_focused || (parent.is_some() && focused_task != Some(root_task));

                let dialog_output = parent
                    .map(|p| self.assigned_output_of(p))
                    .unwrap_or(self.output);
                self.set_assigned_output(view, dialog_output);
                let entry = DialogEntry {
                    view,
                    session,
                    parent,
                    root_task,
                    modality,
                    requested_size,
                };
                let placed = self.dialog_rect(&entry);
                self.dialogs.push(entry);

                if is_background_dialog {
                    // Dialogs created while a shell overlay holds focus, or on a
                    // non-focused/background task (including when focus is on a shell
                    // popup or cleared), are placed without stealing focus, foreground
                    // ownership, or visual stacking from the active surface.
                    // Parentless standalone dialogs created while a shell overlay holds
                    // focus defer focus restoration to overlay exit, matching new app views.
                    if shell_overlay_focused && parent.is_none() {
                        self.touch_mru(view);
                        self.pre_shell_overlay_focus = Some(view);
                    }
                    if let Some(rect) = placed {
                        out.push(self.place_decision(view, PolicyLayer::Application, rect));
                        if let Some(fg) = fg_task
                            && fg != root_task
                        {
                            self.raise_task_group(fg, out);
                        }
                        self.raise_focused_shell_overlay_chain(out);
                    }
                    return;
                }

                let resolved = self.effective_focus_for_view(view);
                if let Some((eff_view, eff_sess, _)) = resolved
                    && eff_view != view
                {
                    // A modeless dialog created while its task has an active task-modal
                    // dialog is placed below the modal dialog and cannot steal focus from it.
                    if let Some(rect) = placed {
                        out.push(self.place_decision(view, PolicyLayer::Application, rect));
                        out.push(PolicyDecision::Raise { view: eff_view });
                    }
                    if self.focused.is_none() {
                        self.focused = Some(eff_view);
                        out.push(PolicyDecision::SetFocus {
                            view: Some(eff_view),
                        });
                        if self.foreground != Some(eff_sess) {
                            self.foreground = Some(eff_sess);
                            out.push(PolicyDecision::SetForeground {
                                session: Some(eff_sess),
                            });
                        }
                    }
                    return;
                }

                self.dismiss_all_popups(out);
                if self.app_views.iter().any(|&(v, _)| v == root_task) {
                    self.touch_mru(root_task);
                }
                self.touch_mru(view);
                self.focused = Some(view);
                if let Some(rect) = placed {
                    out.push(self.place_decision(view, PolicyLayer::Application, rect));
                    out.push(PolicyDecision::Raise { view });
                }
                out.push(PolicyDecision::SetFocus { view: Some(view) });
                if self.foreground != Some(session) {
                    self.foreground = Some(session);
                    out.push(PolicyDecision::SetForeground {
                        session: Some(session),
                    });
                }
            }
            PolicyEvent::ShellOverlayCreated {
                session,
                view,
                rect,
            } => {
                if self.is_known_view(view) {
                    out.push(PolicyDecision::Reject {
                        view: Some(view),
                        reason: PolicyRejectionReason::DuplicateView,
                    });
                    return;
                }
                let entry = ShellOverlayEntry {
                    view,
                    session,
                    requested: rect,
                };
                let placed = self.overlay_rect(&entry);
                self.shell_overlays.push(entry);
                if let Some(r) = placed {
                    out.push(self.place_decision(view, PolicyLayer::Overlay, r));
                }
            }
            PolicyEvent::ShellActivateView { view } => {
                let Some(resolved) = self.effective_focus_for_view(view) else {
                    return;
                };
                if self.focused == Some(resolved.0) && self.popups.is_empty() {
                    return;
                }
                self.dismiss_all_popups(out);
                self.apply_focus_target(Some(resolved), true, out);
            }
            PolicyEvent::FocusTransferred { view } => match view {
                None => {
                    self.dismiss_all_popups(out);
                    self.pre_shell_overlay_focus = None;
                    if self.focused.is_some() {
                        self.focused = None;
                        out.push(PolicyDecision::SetFocus { view: None });
                    }
                }
                Some(target) => {
                    let Some((kind, _)) = self.view_kind_and_session(target) else {
                        return;
                    };
                    let saved_ancestors = self
                        .focused
                        .filter(|fv| self.popups.iter().any(|p| p.view == *fv))
                        .map(|fv| {
                            let mut chain = self.popup_chain_inclusive(fv);
                            if !chain.is_empty() {
                                chain.remove(0);
                            }
                            chain
                        })
                        .unwrap_or_default();
                    let keep = self.popup_chain_inclusive(target);
                    self.dismiss_popups_where(|_, p| !keep.contains(&p.view), out);
                    match kind {
                        ViewKindTag::Popup => {
                            let popup_on_overlay = self
                                .popups
                                .iter()
                                .find(|p| p.view == target)
                                .is_some_and(|p| self.is_shell_overlay(p.root));
                            if !popup_on_overlay {
                                self.pre_shell_overlay_focus = None;
                            }
                            if self.focused != Some(target) {
                                self.focused = Some(target);
                                if self.has_valid_output() {
                                    out.push(PolicyDecision::Raise { view: target });
                                    if let Some(p) = self.popups.iter().find(|p| p.view == target)
                                        && self.task_root_of(p.root).is_some()
                                    {
                                        self.raise_shell_overlays_above_app_popups(out);
                                    }
                                }
                                out.push(PolicyDecision::SetFocus { view: Some(target) });
                            }
                        }
                        ViewKindTag::Application | ViewKindTag::Dialog => {
                            self.pre_shell_overlay_focus = None;
                            if let Some(resolved) = self.effective_focus_for_view(target)
                                && self.focused != Some(resolved.0)
                            {
                                self.apply_focus_target(Some(resolved), false, out);
                            }
                        }
                        ViewKindTag::ShellOverlay => {
                            if self.focused != Some(target) {
                                let prev_is_shell_overlay = self.focused.is_some_and(|fv| {
                                    self.is_shell_overlay(fv)
                                        || saved_ancestors
                                            .iter()
                                            .any(|&anc| self.is_shell_overlay(anc))
                                });
                                if !prev_is_shell_overlay {
                                    self.pre_shell_overlay_focus = self.focused.and_then(|fv| {
                                        if self.effective_focus_for_view(fv).is_some() {
                                            Some(fv)
                                        } else {
                                            saved_ancestors.iter().copied().find(|&v| {
                                                self.effective_focus_for_view(v).is_some()
                                            })
                                        }
                                    });
                                }
                                self.focused = Some(target);
                                if self.has_valid_output() {
                                    out.push(PolicyDecision::Raise { view: target });
                                }
                                out.push(PolicyDecision::SetFocus { view: Some(target) });
                            }
                        }
                        ViewKindTag::Shell => {
                            let prev_is_shell_overlay = self.focused.is_some_and(|fv| {
                                self.is_shell_overlay(fv)
                                    || saved_ancestors
                                        .iter()
                                        .any(|&anc| self.is_shell_overlay(anc))
                            });
                            if prev_is_shell_overlay {
                                self.restore_shell_overlay_focus(out);
                            } else if self.focused.is_some_and(|fv| !self.is_known_view(fv)) {
                                self.restore_focus_from_ancestors(&saved_ancestors, out);
                            }
                        }
                    }
                }
            },
            PolicyEvent::GlobalKey { kind, .. } => match kind {
                PolicyGlobalKey::Switch | PolicyGlobalKey::System => {
                    let tasks = self.top_level_tasks();
                    if tasks.len() <= 1 {
                        return;
                    }
                    let current_task = self
                        .active_app_context_view()
                        .and_then(|fv| self.task_root_of(fv));
                    let current_idx = current_task
                        .and_then(|ct| tasks.iter().position(|&t| t == ct))
                        .unwrap_or(tasks.len() - 1);
                    let next_task = tasks[(current_idx + 1) % tasks.len()];
                    let Some(resolved) = self.effective_focus_for_view(next_task) else {
                        return;
                    };
                    self.dismiss_all_popups(out);
                    self.apply_focus_target(Some(resolved), true, out);
                }
                PolicyGlobalKey::Back => {
                    if let Some((top_idx, topmost)) = self
                        .popups
                        .iter()
                        .enumerate()
                        .max_by(|(i_a, a), (i_b, b)| {
                            a.depth.cmp(&b.depth).then_with(|| i_a.cmp(i_b))
                        })
                        .map(|(i, p)| (i, p.view))
                    {
                        let mut ancestors = self.popup_chain_inclusive(topmost);
                        if !ancestors.is_empty() {
                            ancestors.remove(0);
                        }
                        let had_focus = self.focused == Some(topmost);
                        self.popups.remove(top_idx);
                        out.push(PolicyDecision::Dismiss { view: topmost });
                        if had_focus {
                            self.restore_focus_from_ancestors(&ancestors, out);
                        }
                        return;
                    }
                    if let Some(focused) = self.active_app_context_view() {
                        let depth = self.nav_depths.get(&focused).copied().unwrap_or(0);
                        if depth > 0 {
                            if depth == 1 {
                                self.nav_depths.remove(&focused);
                            } else {
                                self.nav_depths.insert(focused, depth - 1);
                            }
                            out.push(PolicyDecision::Navigate {
                                action: NavigationAction::NavigateBack { focused },
                            });
                            return;
                        }
                    }
                    out.push(PolicyDecision::Navigate {
                        action: NavigationAction::ReturnHome,
                    });
                }
                PolicyGlobalKey::BackLongPress | PolicyGlobalKey::Home => {
                    let had_popup_focus = self
                        .focused
                        .is_some_and(|fv| self.popups.iter().any(|p| p.view == fv));
                    let saved_ancestors = if had_popup_focus {
                        self.focused
                            .map(|fv| {
                                let mut chain = self.popup_chain_inclusive(fv);
                                if !chain.is_empty() {
                                    chain.remove(0);
                                }
                                chain
                            })
                            .unwrap_or_default()
                    } else {
                        Vec::new()
                    };
                    self.dismiss_all_popups(out);
                    if had_popup_focus {
                        self.restore_focus_from_ancestors(&saved_ancestors, out);
                    }
                    out.push(PolicyDecision::Navigate {
                        action: NavigationAction::ReturnHome,
                    });
                }
                PolicyGlobalKey::RegionNext => {
                    self.handle_switch_region(RegionTarget::Next, out);
                }
                PolicyGlobalKey::RegionPrev => {
                    self.handle_switch_region(RegionTarget::Prev, out);
                }
            },
            PolicyEvent::PageLayoutSet { layout } => match layout {
                None => {
                    self.page_layout = None;
                    self.replace_app_area_dependents(false, out);
                }
                Some(spec) => {
                    if let Err(bad_view) = self.validate_page_layout(&spec) {
                        out.push(PolicyDecision::Reject {
                            view: bad_view,
                            reason: PolicyRejectionReason::InvalidPageLayout,
                        });
                        return;
                    }
                    self.page_layout = Some(spec);
                    self.replace_app_area_dependents(false, out);
                }
            },
            PolicyEvent::SwitchRegion { target } => {
                self.handle_switch_region(target, out);
            }
            PolicyEvent::NavigationDepthSet { view, depth } => {
                if self.app_views.iter().any(|&(v, _)| v == view)
                    || self.dialogs.iter().any(|d| d.view == view)
                {
                    if depth == 0 {
                        self.nav_depths.remove(&view);
                    } else {
                        self.nav_depths.insert(view, depth);
                    }
                }
            }
            PolicyEvent::ShellStatusBarHeightChanged { height } => {
                self.status_bar_height = height;
                if self.has_valid_output() && !self.shell_views.is_empty() {
                    self.replace_app_area_dependents(false, out);
                }
            }
            PolicyEvent::ViewDestroyed { session, view } => {
                // First cascade-dismiss any descendant popups of `view` deepest-first.
                let saved_ancestors = if self.popups.iter().any(|p| p.view == view) {
                    let mut chain = self.popup_chain_inclusive(view);
                    if !chain.is_empty() {
                        chain.remove(0);
                    }
                    chain
                } else {
                    Vec::new()
                };
                let dismissed =
                    self.dismiss_popups_where(|pol, p| pol.is_popup_descendant_of(p, view), out);
                let focus_in_dismissed = self.focused.is_some_and(|fv| dismissed.contains(&fv));
                let destroyed_output = self.assigned_output_of(view);
                self.view_outputs.remove(&view);

                if self.popups.iter().any(|p| p.view == view) {
                    let had_focus = self.focused == Some(view) || focus_in_dismissed;
                    self.popups.retain(|p| p.view != view);
                    if had_focus {
                        self.restore_focus_from_ancestors(&saved_ancestors, out);
                    }
                    return;
                }

                if self.shell_views.iter().any(|&(v, _)| v == view) {
                    let bar_h_before = self
                        .output_dimensions(destroyed_output)
                        .map_or(0, |(_, h)| self.clamped_bar_height_for(h));
                    self.shell_views.retain(|&(v, _)| v != view);
                    if !self.has_shell_view_on(destroyed_output)
                        && bar_h_before > 0
                        && self.output_dimensions(destroyed_output).is_some()
                    {
                        self.replace_app_area_dependents_on_output(destroyed_output, false, out);
                    }
                    if focus_in_dismissed {
                        let fallback = self.fallback_focus_target();
                        self.apply_focus_target(fallback, false, out);
                    } else {
                        self.removed_shell_views.push(view);
                    }
                    return;
                }

                if self.shell_overlays.iter().any(|o| o.view == view) {
                    let had_focus = self.focused == Some(view) || focus_in_dismissed;
                    self.shell_overlays.retain(|o| o.view != view);
                    if had_focus {
                        self.restore_shell_overlay_focus(out);
                    }
                    return;
                }

                if let Some(pos) = self.dialogs.iter().position(|d| d.view == view) {
                    let removed = self.dialogs.remove(pos);
                    if self.pre_shell_overlay_focus == Some(view) {
                        self.pre_shell_overlay_focus = removed.parent;
                    }
                    for child in &mut self.dialogs {
                        if child.parent == Some(view) {
                            child.parent = removed.parent;
                        }
                    }
                    self.refresh_dialog_roots();
                    self.mru.retain(|&v| v != view);
                    self.nav_depths.remove(&view);
                    let focus_lost = self.focused == Some(view) || focus_in_dismissed;
                    if focus_lost {
                        if let Some(parent) = removed.parent
                            && let Some(resolved) = self.effective_focus_for_view(parent)
                        {
                            self.apply_focus_target(Some(resolved), false, out);
                        } else {
                            let fallback = self.fallback_focus_target();
                            self.apply_focus_target(fallback, false, out);
                        }
                    } else if self.foreground == Some(session)
                        && !self.session_has_app_or_dialog(session)
                    {
                        let next_session = self.fallback_focus_target().map(|(_, s, _)| s);
                        if self.foreground != next_session {
                            self.foreground = next_session;
                            out.push(PolicyDecision::SetForeground {
                                session: next_session,
                            });
                        }
                    }
                    return;
                }

                // Top-level application view (or unknown view).
                if self.pre_shell_overlay_focus == Some(view) {
                    self.pre_shell_overlay_focus = None;
                }
                let before_dialog_rects: Vec<(PolicyViewId, Option<PolicyRect>)> = self
                    .dialogs
                    .iter()
                    .map(|d| (d.view, self.dialog_rect(d)))
                    .collect();
                self.clear_view_from_page_layout(view);
                for child in &mut self.dialogs {
                    if child.parent == Some(view) {
                        child.parent = None;
                    }
                }
                self.refresh_dialog_roots();
                self.app_views.retain(|&(v, _)| v != view);
                self.mru.retain(|&v| v != view);
                self.nav_depths.remove(&view);
                self.replace_rerooted_dialogs(&before_dialog_rects, out);
                let fallback = self.fallback_focus_target();
                if self.focused == Some(view) || focus_in_dismissed {
                    self.apply_focus_target(fallback, false, out);
                } else if self.foreground == Some(session)
                    && !self.session_has_app_or_dialog(session)
                {
                    let next_session = fallback.map(|(_, s, _)| s);
                    if self.foreground != next_session {
                        self.foreground = next_session;
                        out.push(PolicyDecision::SetForeground {
                            session: next_session,
                        });
                    }
                }
            }
            PolicyEvent::SessionClosed { session } => {
                let had_shell = !self.shell_views.is_empty();
                let bar_h_before = self.clamped_bar_height();
                let closed_shell_views: Vec<PolicyViewId> = self
                    .shell_views
                    .iter()
                    .filter_map(|&(v, s)| (s == session).then_some(v))
                    .collect();
                self.shell_views.retain(|&(_, s)| s != session);
                let shell_cleared = had_shell && self.shell_views.is_empty() && bar_h_before > 0;

                let focus_info = self.focused.and_then(|fv| self.view_kind_and_session(fv));
                let focus_lost = focus_info.is_some_and(|(_, s)| s == session);
                let focus_was_shell_overlay =
                    focus_info.is_some_and(|(k, s)| s == session && k == ViewKindTag::ShellOverlay);
                let focus_was_shell_overlay_popup = self.focused.is_some_and(|fv| {
                    self.popups.iter().any(|p| {
                        p.view == fv && p.session == session && self.is_shell_overlay(p.root)
                    })
                });
                if self.pre_shell_overlay_focus.is_some_and(|v| {
                    self.view_kind_and_session(v)
                        .is_some_and(|(_, s)| s == session)
                }) {
                    self.pre_shell_overlay_focus = None;
                }

                let closed_views: Vec<PolicyViewId> = self
                    .shell_overlays
                    .iter()
                    .filter_map(|o| (o.session == session).then_some(o.view))
                    .chain(
                        self.popups
                            .iter()
                            .filter_map(|p| (p.session == session).then_some(p.view)),
                    )
                    .chain(
                        self.dialogs
                            .iter()
                            .filter_map(|d| (d.session == session).then_some(d.view)),
                    )
                    .chain(
                        self.app_views
                            .iter()
                            .filter_map(|&(v, s)| (s == session).then_some(v)),
                    )
                    .chain(closed_shell_views.iter().copied())
                    .collect();
                for v in closed_views {
                    self.view_outputs.remove(&v);
                }

                self.shell_overlays.retain(|o| o.session != session);
                self.popups.retain(|p| p.session != session);
                self.dialogs.retain(|d| {
                    if d.session == session {
                        self.mru.retain(|&mv| mv != d.view);
                        self.nav_depths.remove(&d.view);
                        false
                    } else {
                        true
                    }
                });
                let removed_apps: Vec<PolicyViewId> = self
                    .app_views
                    .iter()
                    .filter_map(|&(v, s)| (s == session).then_some(v))
                    .collect();
                for v in removed_apps {
                    self.clear_view_from_page_layout(v);
                    self.mru.retain(|&mv| mv != v);
                    self.nav_depths.remove(&v);
                }
                self.app_views.retain(|&(_, s)| s != session);

                if shell_cleared && self.has_valid_output() {
                    self.replace_app_area_dependents(false, out);
                }

                if focus_lost {
                    if focus_was_shell_overlay || focus_was_shell_overlay_popup {
                        self.restore_shell_overlay_focus(out);
                    } else {
                        let fallback = self.fallback_focus_target();
                        self.apply_focus_target(fallback, false, out);
                    }
                } else {
                    self.removed_shell_views.extend(closed_shell_views);
                    if self.foreground == Some(session) {
                        let fallback = self.fallback_focus_target();
                        let next_session = fallback.map(|(_, s, _)| s);
                        if self.foreground != next_session {
                            self.foreground = next_session;
                            out.push(PolicyDecision::SetForeground {
                                session: next_session,
                            });
                        }
                    }
                }
            }
            PolicyEvent::FocusHolderLost { previous } => {
                let saved_ancestors = if self.popups.iter().any(|p| p.view == previous) {
                    let mut chain = self.popup_chain_inclusive(previous);
                    if !chain.is_empty() {
                        chain.remove(0);
                    }
                    chain
                } else {
                    Vec::new()
                };
                let dismissed = self
                    .dismiss_popups_where(|pol, p| pol.is_popup_descendant_of(p, previous), out);
                let focus_lost = self.focused == Some(previous)
                    || self.focused.is_some_and(|fv| dismissed.contains(&fv));
                if !self.shell_overlays.iter().any(|o| o.view == previous)
                    && !self.shell_views.iter().any(|&(v, _)| v == previous)
                {
                    self.view_outputs.remove(&previous);
                }

                if self.popups.iter().any(|p| p.view == previous) {
                    self.popups.retain(|p| p.view != previous);
                    if focus_lost {
                        self.restore_focus_from_ancestors(&saved_ancestors, out);
                    }
                    return;
                }
                if self.shell_overlays.iter().any(|o| o.view == previous) {
                    if focus_lost {
                        self.restore_shell_overlay_focus(out);
                    }
                    return;
                }
                let was_removed_shell = self.removed_shell_views.contains(&previous);
                if self.shell_views.iter().any(|&(v, _)| v == previous) || was_removed_shell {
                    if was_removed_shell {
                        self.removed_shell_views.retain(|&v| v != previous);
                    }
                    if focus_lost {
                        let fallback = self.fallback_focus_target();
                        self.apply_focus_target(fallback, false, out);
                    } else if let Some(target) =
                        self.focused.and_then(|v| self.effective_focus_for_view(v))
                    {
                        self.focus_and_raise_task_group(target, out);
                    }
                    return;
                }
                if let Some(pos) = self.dialogs.iter().position(|d| d.view == previous) {
                    let removed = self.dialogs.remove(pos);
                    if self.pre_shell_overlay_focus == Some(previous) {
                        self.pre_shell_overlay_focus = removed.parent;
                    }
                    for child in &mut self.dialogs {
                        if child.parent == Some(previous) {
                            child.parent = removed.parent;
                        }
                    }
                    self.refresh_dialog_roots();
                    self.mru.retain(|&v| v != previous);
                    self.nav_depths.remove(&previous);
                    if focus_lost {
                        if let Some(parent) = removed.parent
                            && let Some(resolved) = self.effective_focus_for_view(parent)
                        {
                            self.apply_focus_target(Some(resolved), false, out);
                        } else {
                            let fallback = self.fallback_focus_target();
                            self.apply_focus_target(fallback, false, out);
                        }
                    }
                    return;
                }
                if self.pre_shell_overlay_focus == Some(previous) {
                    self.pre_shell_overlay_focus = None;
                }
                let before_dialog_rects: Vec<(PolicyViewId, Option<PolicyRect>)> = self
                    .dialogs
                    .iter()
                    .map(|d| (d.view, self.dialog_rect(d)))
                    .collect();
                self.clear_view_from_page_layout(previous);
                for child in &mut self.dialogs {
                    if child.parent == Some(previous) {
                        child.parent = None;
                    }
                }
                self.refresh_dialog_roots();
                self.app_views.retain(|&(v, _)| v != previous);
                self.mru.retain(|&v| v != previous);
                self.nav_depths.remove(&previous);
                self.replace_rerooted_dialogs(&before_dialog_rects, out);
                if focus_lost {
                    let fallback = self.fallback_focus_target();
                    self.apply_focus_target(fallback, false, out);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use kosmo_types::{HidUsage, MonoTime};

    use super::*;
    use crate::{NoopPolicy, PageSlotId, PageSplit};

    #[test]
    fn wm01_first_app_view_fullscreen() {
        let mut policy = FullscreenPolicy::new(800, 480);
        assert_eq!(policy.output_size(), (800, 480));
        assert_eq!(policy.status_bar_height(), DEFAULT_STATUS_BAR_HEIGHT);
        assert_eq!(policy.focused_view(), None);
        assert_eq!(policy.foreground_session(), None);

        let mut out = Vec::new();
        let (s1, v1) = (PolicySessionId(1), PolicyViewId(10));
        policy.handle(
            PolicyEvent::ViewCreated {
                session: s1,
                view: v1,
                role: PolicyRole::Application,
            },
            &mut out,
        );

        assert_eq!(policy.focused_view(), Some(v1));
        assert_eq!(policy.foreground_session(), Some(s1));
        assert_eq!(
            out,
            vec![
                PolicyDecision::Place {
                    view: v1,
                    output: PolicyOutputId(0),
                    layer: PolicyLayer::Application,
                    rect: PolicyRect::new(0, 0, 800, 480),
                },
                PolicyDecision::SetFocus { view: Some(v1) },
                PolicyDecision::SetForeground { session: Some(s1) },
            ]
        );
    }

    #[test]
    fn wm02_second_app_view_takes_fullscreen() {
        let mut policy = FullscreenPolicy::new(800, 480);
        let mut out = Vec::new();
        let (s1, s2) = (PolicySessionId(1), PolicySessionId(2));
        let (v1, v2) = (PolicyViewId(10), PolicyViewId(20));

        policy.handle(
            PolicyEvent::ViewCreated {
                session: s1,
                view: v1,
                role: PolicyRole::Application,
            },
            &mut out,
        );
        out.clear();

        policy.handle(
            PolicyEvent::ViewCreated {
                session: s2,
                view: v2,
                role: PolicyRole::Application,
            },
            &mut out,
        );
        assert_eq!(policy.focused_view(), Some(v2));
        assert_eq!(policy.foreground_session(), Some(s2));
        assert_eq!(
            out,
            vec![
                PolicyDecision::Place {
                    view: v2,
                    output: PolicyOutputId(0),
                    layer: PolicyLayer::Application,
                    rect: PolicyRect::new(0, 0, 800, 480),
                },
                PolicyDecision::Raise { view: v2 },
                PolicyDecision::SetFocus { view: Some(v2) },
                PolicyDecision::SetForeground { session: Some(s2) },
            ]
        );
    }

    #[test]
    fn wm03_shell_activate_switches_view() {
        let mut policy = FullscreenPolicy::new(800, 480);
        let mut out = Vec::new();
        let (s1, s2) = (PolicySessionId(1), PolicySessionId(2));
        let (v1, v2) = (PolicyViewId(10), PolicyViewId(20));

        for (session, view) in [(s1, v1), (s2, v2)] {
            policy.handle(
                PolicyEvent::ViewCreated {
                    session,
                    view,
                    role: PolicyRole::Application,
                },
                &mut out,
            );
        }
        out.clear();

        policy.handle(PolicyEvent::ShellActivateView { view: v1 }, &mut out);
        assert_eq!(policy.focused_view(), Some(v1));
        assert_eq!(policy.foreground_session(), Some(s1));
        assert_eq!(
            out,
            vec![
                PolicyDecision::Raise { view: v1 },
                PolicyDecision::SetFocus { view: Some(v1) },
                PolicyDecision::SetForeground { session: Some(s1) },
            ]
        );
    }

    #[test]
    fn wm04_global_switch_key_cycles_apps() {
        let mut policy = FullscreenPolicy::new(800, 480);
        let mut out = Vec::new();
        let usage = HidUsage::new(0x07, 0x2B);

        // Zero or one app view -> no-op.
        policy.handle(
            PolicyEvent::GlobalKey {
                usage,
                kind: PolicyGlobalKey::Switch,
                time: MonoTime::from_nanos(10),
            },
            &mut out,
        );
        assert!(out.is_empty());

        let (s1, s2, s3) = (PolicySessionId(1), PolicySessionId(2), PolicySessionId(3));
        let (v1, v2, v3) = (PolicyViewId(10), PolicyViewId(20), PolicyViewId(30));
        policy.handle(
            PolicyEvent::ViewCreated {
                session: s1,
                view: v1,
                role: PolicyRole::Application,
            },
            &mut out,
        );
        out.clear();
        policy.handle(
            PolicyEvent::GlobalKey {
                usage,
                kind: PolicyGlobalKey::Switch,
                time: MonoTime::from_nanos(20),
            },
            &mut out,
        );
        assert!(out.is_empty());

        for (session, view) in [(s2, v2), (s3, v3)] {
            policy.handle(
                PolicyEvent::ViewCreated {
                    session,
                    view,
                    role: PolicyRole::Application,
                },
                &mut out,
            );
        }
        // Currently focused: v3 (index 2). Cycling visits v1 -> v2 -> v3.
        for (expected_view, expected_sess, kind, t) in [
            (v1, s1, PolicyGlobalKey::Switch, 30),
            (v2, s2, PolicyGlobalKey::System, 40),
            (v3, s3, PolicyGlobalKey::Switch, 50),
        ] {
            out.clear();
            policy.handle(
                PolicyEvent::GlobalKey {
                    usage,
                    kind,
                    time: MonoTime::from_nanos(t),
                },
                &mut out,
            );
            assert_eq!(policy.focused_view(), Some(expected_view));
            assert_eq!(policy.foreground_session(), Some(expected_sess));
            assert_eq!(
                out,
                vec![
                    PolicyDecision::Raise {
                        view: expected_view
                    },
                    PolicyDecision::SetFocus {
                        view: Some(expected_view)
                    },
                    PolicyDecision::SetForeground {
                        session: Some(expected_sess)
                    },
                ]
            );
        }

        // Verify GlobalKey cycling updates MRU order:
        // cycle v3 -> v1 -> v2 so v1 was focused immediately prior to v2
        // (and is not the last element of app_views). Destroying v2 must fall
        // back to v1 rather than v3.
        for t in [60, 70] {
            out.clear();
            policy.handle(
                PolicyEvent::GlobalKey {
                    usage,
                    kind: PolicyGlobalKey::Switch,
                    time: MonoTime::from_nanos(t),
                },
                &mut out,
            );
        }
        assert_eq!(policy.focused_view(), Some(v2));

        out.clear();
        policy.handle(
            PolicyEvent::ViewDestroyed {
                session: s2,
                view: v2,
            },
            &mut out,
        );
        assert_eq!(policy.focused_view(), Some(v1));
        assert_eq!(policy.foreground_session(), Some(s1));
        assert_eq!(
            out,
            vec![
                PolicyDecision::Raise { view: v1 },
                PolicyDecision::SetFocus { view: Some(v1) },
                PolicyDecision::SetForeground { session: Some(s1) },
            ]
        );
    }

    #[test]
    fn wm05_activate_focused_view_idempotent() {
        let mut policy = FullscreenPolicy::new(800, 480);
        let mut out = Vec::new();
        let (s1, v1) = (PolicySessionId(1), PolicyViewId(10));
        policy.handle(
            PolicyEvent::ViewCreated {
                session: s1,
                view: v1,
                role: PolicyRole::Application,
            },
            &mut out,
        );
        out.clear();

        policy.handle(PolicyEvent::ShellActivateView { view: v1 }, &mut out);
        assert!(out.is_empty());
        assert_eq!(policy.focused_view(), Some(v1));
        assert_eq!(policy.foreground_session(), Some(s1));
    }

    #[test]
    fn wm06_activate_invalid_or_shell_view_ignored() {
        let mut policy = FullscreenPolicy::new(800, 480);
        let mut out = Vec::new();
        let (s_app, s_shell) = (PolicySessionId(1), PolicySessionId(2));
        let (v_app, v_shell) = (PolicyViewId(10), PolicyViewId(20));

        policy.handle(
            PolicyEvent::ViewCreated {
                session: s_app,
                view: v_app,
                role: PolicyRole::Application,
            },
            &mut out,
        );
        policy.handle(
            PolicyEvent::ViewCreated {
                session: s_shell,
                view: v_shell,
                role: PolicyRole::Shell,
            },
            &mut out,
        );

        for target in [PolicyViewId(999), v_shell] {
            out.clear();
            policy.handle(PolicyEvent::ShellActivateView { view: target }, &mut out);
            assert!(out.is_empty());
            assert_eq!(policy.focused_view(), Some(v_app));
            assert_eq!(policy.foreground_session(), Some(s_app));
        }

        // Creating and destroying an app view leaves its id ineligible for activation.
        let (s_dead, v_dead) = (PolicySessionId(3), PolicyViewId(30));
        policy.handle(
            PolicyEvent::ViewCreated {
                session: s_dead,
                view: v_dead,
                role: PolicyRole::Application,
            },
            &mut out,
        );
        policy.handle(
            PolicyEvent::ViewDestroyed {
                session: s_dead,
                view: v_dead,
            },
            &mut out,
        );
        assert_eq!(policy.focused_view(), Some(v_app));
        assert_eq!(policy.foreground_session(), Some(s_app));

        out.clear();
        policy.handle(PolicyEvent::ShellActivateView { view: v_dead }, &mut out);
        assert!(out.is_empty());
        assert_eq!(policy.focused_view(), Some(v_app));
        assert_eq!(policy.foreground_session(), Some(s_app));
    }

    #[test]
    fn wm07_shell_status_bar_coexists_without_stealing_focus() {
        let mut policy = FullscreenPolicy::new(800, 480);
        let mut out = Vec::new();
        let (s_app, s_shell) = (PolicySessionId(1), PolicySessionId(2));
        let (v_app, v_shell, v_app2) = (PolicyViewId(10), PolicyViewId(20), PolicyViewId(30));

        policy.handle(
            PolicyEvent::ViewCreated {
                session: s_app,
                view: v_app,
                role: PolicyRole::Application,
            },
            &mut out,
        );
        out.clear();

        // Creating the first shell view places it in the top status bar and shrinks
        // existing application views to the remaining non-overlapping area without
        // stealing focus or foreground.
        policy.handle(
            PolicyEvent::ViewCreated {
                session: s_shell,
                view: v_shell,
                role: PolicyRole::Shell,
            },
            &mut out,
        );
        assert_eq!(policy.focused_view(), Some(v_app));
        assert_eq!(policy.foreground_session(), Some(s_app));
        assert_eq!(
            out,
            vec![
                PolicyDecision::Place {
                    view: v_shell,
                    output: PolicyOutputId(0),
                    layer: PolicyLayer::Shell,
                    rect: PolicyRect::new(0, 0, 800, 24),
                },
                PolicyDecision::Place {
                    view: v_app,
                    output: PolicyOutputId(0),
                    layer: PolicyLayer::Application,
                    rect: PolicyRect::new(0, 24, 800, 456),
                },
            ]
        );

        // Subsequent application views also land in the remaining non-overlapping area.
        out.clear();
        policy.handle(
            PolicyEvent::ViewCreated {
                session: s_app,
                view: v_app2,
                role: PolicyRole::Application,
            },
            &mut out,
        );
        assert_eq!(
            out,
            vec![
                PolicyDecision::Place {
                    view: v_app2,
                    output: PolicyOutputId(0),
                    layer: PolicyLayer::Application,
                    rect: PolicyRect::new(0, 24, 800, 456),
                },
                PolicyDecision::Raise { view: v_app2 },
                PolicyDecision::SetFocus { view: Some(v_app2) },
                PolicyDecision::SetForeground {
                    session: Some(s_app)
                },
            ]
        );

        // With status_bar_height == 0, both shell and app get full output without re-placing apps.
        let mut zero_bar = FullscreenPolicy::new(800, 480).with_status_bar_height(0);
        out.clear();
        zero_bar.handle(
            PolicyEvent::ViewCreated {
                session: s_app,
                view: v_app,
                role: PolicyRole::Application,
            },
            &mut out,
        );
        out.clear();
        zero_bar.handle(
            PolicyEvent::ViewCreated {
                session: s_shell,
                view: v_shell,
                role: PolicyRole::Shell,
            },
            &mut out,
        );
        assert_eq!(
            out,
            vec![PolicyDecision::Place {
                view: v_shell,
                output: PolicyOutputId(0),
                layer: PolicyLayer::Shell,
                rect: PolicyRect::new(0, 0, 800, 480),
            }]
        );
    }

    #[test]
    fn wm08_output_resize_relayouts_all_views() {
        let mut policy = FullscreenPolicy::with_output(PolicyOutputId(1), 800, 480);
        let mut out = Vec::new();
        let (s1, s2, s_shell) = (PolicySessionId(1), PolicySessionId(2), PolicySessionId(3));
        let (v1, v2, v_shell) = (PolicyViewId(10), PolicyViewId(11), PolicyViewId(20));

        for (session, view) in [(s1, v1), (s2, v2)] {
            policy.handle(
                PolicyEvent::ViewCreated {
                    session,
                    view,
                    role: PolicyRole::Application,
                },
                &mut out,
            );
        }
        policy.handle(
            PolicyEvent::ViewCreated {
                session: s_shell,
                view: v_shell,
                role: PolicyRole::Shell,
            },
            &mut out,
        );
        out.clear();

        // Unrelated output is ignored.
        policy.handle(
            PolicyEvent::OutputConfigured {
                output: PolicyOutputId(0),
                width: 320,
                height: 240,
            },
            &mut out,
        );
        assert!(out.is_empty());
        assert_eq!(policy.output_size(), (800, 480));

        // Tracked output resize re-places shell and all app views.
        policy.handle(
            PolicyEvent::OutputConfigured {
                output: PolicyOutputId(1),
                width: 640,
                height: 360,
            },
            &mut out,
        );
        assert_eq!(policy.output_size(), (640, 360));
        assert_eq!(
            out,
            vec![
                PolicyDecision::Place {
                    view: v_shell,
                    output: PolicyOutputId(1),
                    layer: PolicyLayer::Shell,
                    rect: PolicyRect::new(0, 0, 640, 24),
                },
                PolicyDecision::Place {
                    view: v1,
                    output: PolicyOutputId(1),
                    layer: PolicyLayer::Application,
                    rect: PolicyRect::new(0, 24, 640, 336),
                },
                PolicyDecision::Place {
                    view: v2,
                    output: PolicyOutputId(1),
                    layer: PolicyLayer::Application,
                    rect: PolicyRect::new(0, 24, 640, 336),
                },
            ]
        );
    }

    #[test]
    fn wm09_focused_view_disappeared_fallback_and_empty() {
        let mut policy = FullscreenPolicy::new(800, 480);
        let mut out = Vec::new();
        let (s1, s2, s3) = (PolicySessionId(1), PolicySessionId(2), PolicySessionId(3));
        let (v1, v2, v3) = (PolicyViewId(10), PolicyViewId(20), PolicyViewId(30));

        for (session, view) in [(s1, v1), (s2, v2), (s3, v3)] {
            policy.handle(
                PolicyEvent::ViewCreated {
                    session,
                    view,
                    role: PolicyRole::Application,
                },
                &mut out,
            );
        }
        // Activate v1 so MRU order is [v2, v3, v1].
        policy.handle(PolicyEvent::ShellActivateView { view: v1 }, &mut out);
        out.clear();

        // Destroying focused v1 falls back to v3 (most recently focused remaining view).
        policy.handle(
            PolicyEvent::ViewDestroyed {
                session: s1,
                view: v1,
            },
            &mut out,
        );
        assert_eq!(policy.focused_view(), Some(v3));
        assert_eq!(policy.foreground_session(), Some(s3));
        assert_eq!(
            out,
            vec![
                PolicyDecision::Raise { view: v3 },
                PolicyDecision::SetFocus { view: Some(v3) },
                PolicyDecision::SetForeground { session: Some(s3) },
            ]
        );

        // Destroying v3 falls back to v2.
        out.clear();
        policy.handle(
            PolicyEvent::ViewDestroyed {
                session: s3,
                view: v3,
            },
            &mut out,
        );
        assert_eq!(policy.focused_view(), Some(v2));
        assert_eq!(policy.foreground_session(), Some(s2));
        assert_eq!(
            out,
            vec![
                PolicyDecision::Raise { view: v2 },
                PolicyDecision::SetFocus { view: Some(v2) },
                PolicyDecision::SetForeground { session: Some(s2) },
            ]
        );

        // Destroying the last view clears focus and foreground.
        out.clear();
        policy.handle(
            PolicyEvent::ViewDestroyed {
                session: s2,
                view: v2,
            },
            &mut out,
        );
        assert_eq!(policy.focused_view(), None);
        assert_eq!(policy.foreground_session(), None);
        assert_eq!(
            out,
            vec![
                PolicyDecision::SetFocus { view: None },
                PolicyDecision::SetForeground { session: None },
            ]
        );
    }

    #[test]
    fn wm10_session_closed_and_focus_holder_lost() {
        let mut policy = FullscreenPolicy::new(800, 480);
        let mut out = Vec::new();
        let (s1, s2, s3) = (PolicySessionId(1), PolicySessionId(2), PolicySessionId(3));
        let (v1, v2a, v2b) = (PolicyViewId(10), PolicyViewId(20), PolicyViewId(21));
        let (v3a, v3b) = (PolicyViewId(30), PolicyViewId(31));

        for (session, view) in [(s1, v1), (s2, v2a), (s2, v2b)] {
            policy.handle(
                PolicyEvent::ViewCreated {
                    session,
                    view,
                    role: PolicyRole::Application,
                },
                &mut out,
            );
        }
        out.clear();

        // Closing multi-view session s2 purges both v2a and v2b and falls back directly to v1/s1.
        policy.handle(PolicyEvent::SessionClosed { session: s2 }, &mut out);
        assert_eq!(policy.focused_view(), Some(v1));
        assert_eq!(policy.foreground_session(), Some(s1));
        assert_eq!(
            out,
            vec![
                PolicyDecision::Raise { view: v1 },
                PolicyDecision::SetFocus { view: Some(v1) },
                PolicyDecision::SetForeground { session: Some(s1) },
            ]
        );

        // Follow-up FocusHolderLost(v2b) and ShellActivateView(v2a) emit nothing.
        out.clear();
        policy.handle(PolicyEvent::FocusHolderLost { previous: v2b }, &mut out);
        assert!(out.is_empty());
        policy.handle(PolicyEvent::ShellActivateView { view: v2a }, &mut out);
        assert!(out.is_empty());

        // Multi-view FocusHolderLost: losing v3b falls back to sibling v3a within s3
        // without emitting a redundant SetForeground.
        for (session, view) in [(s3, v3a), (s3, v3b)] {
            policy.handle(
                PolicyEvent::ViewCreated {
                    session,
                    view,
                    role: PolicyRole::Application,
                },
                &mut out,
            );
        }
        out.clear();
        policy.handle(PolicyEvent::FocusHolderLost { previous: v3b }, &mut out);
        assert_eq!(policy.focused_view(), Some(v3a));
        assert_eq!(policy.foreground_session(), Some(s3));
        assert_eq!(
            out,
            vec![
                PolicyDecision::Raise { view: v3a },
                PolicyDecision::SetFocus { view: Some(v3a) },
            ]
        );

        // Losing v3a falls back across session to v1/s1.
        out.clear();
        policy.handle(PolicyEvent::FocusHolderLost { previous: v3a }, &mut out);
        assert_eq!(policy.focused_view(), Some(v1));
        assert_eq!(policy.foreground_session(), Some(s1));
        assert_eq!(
            out,
            vec![
                PolicyDecision::Raise { view: v1 },
                PolicyDecision::SetFocus { view: Some(v1) },
                PolicyDecision::SetForeground { session: Some(s1) },
            ]
        );

        // Standalone FocusHolderLost for the final view clears focus and foreground.
        out.clear();
        policy.handle(PolicyEvent::FocusHolderLost { previous: v1 }, &mut out);
        assert_eq!(policy.focused_view(), None);
        assert_eq!(policy.foreground_session(), None);
        assert_eq!(
            out,
            vec![
                PolicyDecision::SetFocus { view: None },
                PolicyDecision::SetForeground { session: None },
            ]
        );
    }

    #[test]
    fn zero_dimension_output_emits_no_empty_place() {
        let mut policy = FullscreenPolicy::new(0, 480);
        let mut out = Vec::new();
        let (s1, v1, v_shell) = (PolicySessionId(1), PolicyViewId(1), PolicyViewId(2));

        policy.handle(
            PolicyEvent::ViewCreated {
                session: s1,
                view: v1,
                role: PolicyRole::Application,
            },
            &mut out,
        );
        assert_eq!(
            out,
            vec![
                PolicyDecision::SetFocus { view: Some(v1) },
                PolicyDecision::SetForeground { session: Some(s1) },
            ]
        );

        out.clear();
        policy.handle(
            PolicyEvent::ViewCreated {
                session: s1,
                view: v_shell,
                role: PolicyRole::Shell,
            },
            &mut out,
        );
        assert!(out.is_empty());

        // Resizing to zero dimensions also emits no Place decisions.
        policy.handle(
            PolicyEvent::OutputConfigured {
                output: PolicyOutputId(0),
                width: 800,
                height: 0,
            },
            &mut out,
        );
        assert!(out.is_empty());

        // Resizing to a valid output places both shell and app views.
        policy.handle(
            PolicyEvent::OutputConfigured {
                output: PolicyOutputId(0),
                width: 320,
                height: 200,
            },
            &mut out,
        );
        assert_eq!(
            out,
            vec![
                PolicyDecision::Place {
                    view: v_shell,
                    output: PolicyOutputId(0),
                    layer: PolicyLayer::Shell,
                    rect: PolicyRect::new(0, 0, 320, 24),
                },
                PolicyDecision::Place {
                    view: v1,
                    output: PolicyOutputId(0),
                    layer: PolicyLayer::Application,
                    rect: PolicyRect::new(0, 24, 320, 176),
                },
            ]
        );
    }

    #[test]
    fn shell_destroy_and_close_restore_fullscreen_app_area() {
        let mut policy = FullscreenPolicy::new(800, 480);
        let mut out = Vec::new();
        let (s_app, s_shell) = (PolicySessionId(1), PolicySessionId(2));
        let (v_app, v_shell) = (PolicyViewId(10), PolicyViewId(20));

        policy.handle(
            PolicyEvent::ViewCreated {
                session: s_app,
                view: v_app,
                role: PolicyRole::Application,
            },
            &mut out,
        );
        policy.handle(
            PolicyEvent::ViewCreated {
                session: s_shell,
                view: v_shell,
                role: PolicyRole::Shell,
            },
            &mut out,
        );
        out.clear();

        // Destroying the shell view restores full output to app views without touching focus.
        policy.handle(
            PolicyEvent::ViewDestroyed {
                session: s_shell,
                view: v_shell,
            },
            &mut out,
        );
        assert_eq!(policy.focused_view(), Some(v_app));
        assert_eq!(policy.foreground_session(), Some(s_app));
        assert_eq!(
            out,
            vec![PolicyDecision::Place {
                view: v_app,
                output: PolicyOutputId(0),
                layer: PolicyLayer::Application,
                rect: PolicyRect::new(0, 0, 800, 480),
            }]
        );

        // Recreate shell view then close the shell session -> also restores fullscreen.
        out.clear();
        policy.handle(
            PolicyEvent::ViewCreated {
                session: s_shell,
                view: PolicyViewId(21),
                role: PolicyRole::Shell,
            },
            &mut out,
        );
        out.clear();
        policy.handle(PolicyEvent::SessionClosed { session: s_shell }, &mut out);
        assert_eq!(policy.focused_view(), Some(v_app));
        assert_eq!(policy.foreground_session(), Some(s_app));
        assert_eq!(
            out,
            vec![PolicyDecision::Place {
                view: v_app,
                output: PolicyOutputId(0),
                layer: PolicyLayer::Application,
                rect: PolicyRect::new(0, 0, 800, 480),
            }]
        );
    }

    #[test]
    fn destroying_non_focused_app_view_preserves_focus() {
        let mut policy = FullscreenPolicy::new(800, 480);
        let mut out = Vec::new();
        let (s1, s2) = (PolicySessionId(1), PolicySessionId(2));
        let (v1, v2) = (PolicyViewId(10), PolicyViewId(20));

        for (session, view) in [(s1, v1), (s2, v2)] {
            policy.handle(
                PolicyEvent::ViewCreated {
                    session,
                    view,
                    role: PolicyRole::Application,
                },
                &mut out,
            );
        }
        out.clear();

        policy.handle(
            PolicyEvent::ViewDestroyed {
                session: s1,
                view: v1,
            },
            &mut out,
        );
        assert!(out.is_empty());
        assert_eq!(policy.focused_view(), Some(v2));
        assert_eq!(policy.foreground_session(), Some(s2));
    }

    #[test]
    fn output_transition_from_zero_to_valid_raises_focused_view() {
        // Case 1: 0x0 start -> create v1, v2 -> activate v1 -> OutputConfigured(800, 480)
        // must place v1 and v2, then raise focused v1.
        let mut policy = FullscreenPolicy::new(0, 0);
        let mut out = Vec::new();
        let (s1, s2) = (PolicySessionId(1), PolicySessionId(2));
        let (v1, v2) = (PolicyViewId(10), PolicyViewId(20));

        for (session, view) in [(s1, v1), (s2, v2)] {
            policy.handle(
                PolicyEvent::ViewCreated {
                    session,
                    view,
                    role: PolicyRole::Application,
                },
                &mut out,
            );
        }
        policy.handle(PolicyEvent::ShellActivateView { view: v1 }, &mut out);
        assert_eq!(policy.focused_view(), Some(v1));
        out.clear();

        policy.handle(
            PolicyEvent::OutputConfigured {
                output: PolicyOutputId(0),
                width: 800,
                height: 480,
            },
            &mut out,
        );
        assert_eq!(
            out,
            vec![
                PolicyDecision::Place {
                    view: v1,
                    output: PolicyOutputId(0),
                    layer: PolicyLayer::Application,
                    rect: PolicyRect::new(0, 0, 800, 480),
                },
                PolicyDecision::Place {
                    view: v2,
                    output: PolicyOutputId(0),
                    layer: PolicyLayer::Application,
                    rect: PolicyRect::new(0, 0, 800, 480),
                },
                PolicyDecision::Raise { view: v1 },
            ]
        );

        // Case 2: valid (v1 raised) -> 0x0 (focus switched to v2) -> valid
        // must also raise v2 because Place preserves pre-existing stacking order.
        let mut policy = FullscreenPolicy::new(800, 480);
        out.clear();
        for (session, view) in [(s1, v1), (s2, v2)] {
            policy.handle(
                PolicyEvent::ViewCreated {
                    session,
                    view,
                    role: PolicyRole::Application,
                },
                &mut out,
            );
        }
        policy.handle(PolicyEvent::ShellActivateView { view: v1 }, &mut out);
        policy.handle(
            PolicyEvent::OutputConfigured {
                output: PolicyOutputId(0),
                width: 0,
                height: 0,
            },
            &mut out,
        );
        policy.handle(PolicyEvent::ShellActivateView { view: v2 }, &mut out);
        assert_eq!(policy.focused_view(), Some(v2));
        out.clear();

        policy.handle(
            PolicyEvent::OutputConfigured {
                output: PolicyOutputId(0),
                width: 800,
                height: 480,
            },
            &mut out,
        );
        assert_eq!(
            out,
            vec![
                PolicyDecision::Place {
                    view: v1,
                    output: PolicyOutputId(0),
                    layer: PolicyLayer::Application,
                    rect: PolicyRect::new(0, 0, 800, 480),
                },
                PolicyDecision::Place {
                    view: v2,
                    output: PolicyOutputId(0),
                    layer: PolicyLayer::Application,
                    rect: PolicyRect::new(0, 0, 800, 480),
                },
                PolicyDecision::Raise { view: v2 },
            ]
        );
    }

    #[test]
    fn duplicate_view_id_with_opposite_role_is_ignored() {
        let mut policy = FullscreenPolicy::new(800, 480);
        let mut out = Vec::new();
        let (s_app, s_shell) = (PolicySessionId(1), PolicySessionId(2));
        let (v_app, v_shell) = (PolicyViewId(10), PolicyViewId(20));

        policy.handle(
            PolicyEvent::ViewCreated {
                session: s_app,
                view: v_app,
                role: PolicyRole::Application,
            },
            &mut out,
        );
        policy.handle(
            PolicyEvent::ViewCreated {
                session: s_shell,
                view: v_shell,
                role: PolicyRole::Shell,
            },
            &mut out,
        );

        // App -> Shell duplicate attempt is ignored.
        out.clear();
        policy.handle(
            PolicyEvent::ViewCreated {
                session: s_shell,
                view: v_app,
                role: PolicyRole::Shell,
            },
            &mut out,
        );
        assert!(out.is_empty());
        assert_eq!(policy.focused_view(), Some(v_app));
        assert_eq!(policy.foreground_session(), Some(s_app));

        // Shell -> App duplicate attempt is ignored.
        out.clear();
        policy.handle(
            PolicyEvent::ViewCreated {
                session: s_app,
                view: v_shell,
                role: PolicyRole::Application,
            },
            &mut out,
        );
        assert!(out.is_empty());
        assert_eq!(policy.focused_view(), Some(v_app));
        assert_eq!(policy.foreground_session(), Some(s_app));

        // OutputConfigured places each view exactly once in its original layer.
        out.clear();
        policy.handle(
            PolicyEvent::OutputConfigured {
                output: PolicyOutputId(0),
                width: 640,
                height: 360,
            },
            &mut out,
        );
        assert_eq!(
            out,
            vec![
                PolicyDecision::Place {
                    view: v_shell,
                    output: PolicyOutputId(0),
                    layer: PolicyLayer::Shell,
                    rect: PolicyRect::new(0, 0, 640, 24),
                },
                PolicyDecision::Place {
                    view: v_app,
                    output: PolicyOutputId(0),
                    layer: PolicyLayer::Application,
                    rect: PolicyRect::new(0, 24, 640, 336),
                },
            ]
        );

        // Destroying both views leaves no stale entry in either role list.
        out.clear();
        policy.handle(
            PolicyEvent::ViewDestroyed {
                session: s_shell,
                view: v_shell,
            },
            &mut out,
        );
        assert_eq!(
            out,
            vec![PolicyDecision::Place {
                view: v_app,
                output: PolicyOutputId(0),
                layer: PolicyLayer::Application,
                rect: PolicyRect::new(0, 0, 640, 360),
            }]
        );

        out.clear();
        policy.handle(
            PolicyEvent::ViewDestroyed {
                session: s_app,
                view: v_app,
            },
            &mut out,
        );
        assert_eq!(
            out,
            vec![
                PolicyDecision::SetFocus { view: None },
                PolicyDecision::SetForeground { session: None },
            ]
        );
        assert_eq!(policy.focused_view(), None);
        assert_eq!(policy.foreground_session(), None);

        out.clear();
        policy.handle(
            PolicyEvent::OutputConfigured {
                output: PolicyOutputId(0),
                width: 800,
                height: 480,
            },
            &mut out,
        );
        assert!(out.is_empty());
    }

    #[test]
    fn clamped_status_bar_height_edge_cases() {
        let (s_app, s_shell) = (PolicySessionId(1), PolicySessionId(2));
        let (v_app, v_shell) = (PolicyViewId(10), PolicyViewId(20));

        // height == 1 -> bar_h clamps to 0, so both shell and app get (0, 0, width, 1).
        let mut policy_h1 = FullscreenPolicy::new(800, 1);
        let mut out = Vec::new();
        policy_h1.handle(
            PolicyEvent::ViewCreated {
                session: s_app,
                view: v_app,
                role: PolicyRole::Application,
            },
            &mut out,
        );
        assert_eq!(
            out,
            vec![
                PolicyDecision::Place {
                    view: v_app,
                    output: PolicyOutputId(0),
                    layer: PolicyLayer::Application,
                    rect: PolicyRect::new(0, 0, 800, 1),
                },
                PolicyDecision::SetFocus { view: Some(v_app) },
                PolicyDecision::SetForeground {
                    session: Some(s_app)
                },
            ]
        );

        out.clear();
        policy_h1.handle(
            PolicyEvent::ViewCreated {
                session: s_shell,
                view: v_shell,
                role: PolicyRole::Shell,
            },
            &mut out,
        );
        assert_eq!(
            out,
            vec![PolicyDecision::Place {
                view: v_shell,
                output: PolicyOutputId(0),
                layer: PolicyLayer::Shell,
                rect: PolicyRect::new(0, 0, 800, 1),
            }]
        );

        // height == 20 with default status_bar_height == 24 -> bar_h clamps to 19,
        // so shell gets (0, 0, width, 19) and app gets (0, 19, width, 1).
        let mut policy_h20 = FullscreenPolicy::new(800, 20);
        out.clear();
        policy_h20.handle(
            PolicyEvent::ViewCreated {
                session: s_app,
                view: v_app,
                role: PolicyRole::Application,
            },
            &mut out,
        );
        out.clear();
        policy_h20.handle(
            PolicyEvent::ViewCreated {
                session: s_shell,
                view: v_shell,
                role: PolicyRole::Shell,
            },
            &mut out,
        );
        assert_eq!(
            out,
            vec![
                PolicyDecision::Place {
                    view: v_shell,
                    output: PolicyOutputId(0),
                    layer: PolicyLayer::Shell,
                    rect: PolicyRect::new(0, 0, 800, 19),
                },
                PolicyDecision::Place {
                    view: v_app,
                    output: PolicyOutputId(0),
                    layer: PolicyLayer::Application,
                    rect: PolicyRect::new(0, 19, 800, 1),
                },
            ]
        );
    }

    #[test]
    fn multiple_shell_views_lifecycle() {
        let mut policy = FullscreenPolicy::new(800, 480);
        let mut out = Vec::new();
        let (s_app, s_shell) = (PolicySessionId(1), PolicySessionId(2));
        let (v_app, v_shell1, v_shell2) = (PolicyViewId(10), PolicyViewId(20), PolicyViewId(21));

        policy.handle(
            PolicyEvent::ViewCreated {
                session: s_app,
                view: v_app,
                role: PolicyRole::Application,
            },
            &mut out,
        );
        policy.handle(
            PolicyEvent::ViewCreated {
                session: s_shell,
                view: v_shell1,
                role: PolicyRole::Shell,
            },
            &mut out,
        );

        // Adding a 2nd shell view (1 -> 2) places only the new shell view without re-placing apps.
        out.clear();
        policy.handle(
            PolicyEvent::ViewCreated {
                session: s_shell,
                view: v_shell2,
                role: PolicyRole::Shell,
            },
            &mut out,
        );
        assert_eq!(
            out,
            vec![PolicyDecision::Place {
                view: v_shell2,
                output: PolicyOutputId(0),
                layer: PolicyLayer::Shell,
                rect: PolicyRect::new(0, 0, 800, 24),
            }]
        );
        assert_eq!(policy.focused_view(), Some(v_app));
        assert_eq!(policy.foreground_session(), Some(s_app));

        // Destroying one of two shell views (2 -> 1) does not restore fullscreen app rect.
        out.clear();
        policy.handle(
            PolicyEvent::ViewDestroyed {
                session: s_shell,
                view: v_shell1,
            },
            &mut out,
        );
        assert!(out.is_empty());
        assert_eq!(policy.focused_view(), Some(v_app));
        assert_eq!(policy.foreground_session(), Some(s_app));

        // Destroying the last shell view (1 -> 0) restores fullscreen app rect
        // without touching focus or foreground.
        out.clear();
        policy.handle(
            PolicyEvent::ViewDestroyed {
                session: s_shell,
                view: v_shell2,
            },
            &mut out,
        );
        assert_eq!(
            out,
            vec![PolicyDecision::Place {
                view: v_app,
                output: PolicyOutputId(0),
                layer: PolicyLayer::Application,
                rect: PolicyRect::new(0, 0, 800, 480),
            }]
        );
        assert_eq!(policy.focused_view(), Some(v_app));
        assert_eq!(policy.foreground_session(), Some(s_app));
    }

    #[test]
    fn noop_policy_emits_nothing() {
        let mut noop = NoopPolicy;
        let mut out = Vec::new();
        noop.handle(
            PolicyEvent::ViewCreated {
                session: PolicySessionId(1),
                view: PolicyViewId(1),
                role: PolicyRole::Application,
            },
            &mut out,
        );
        assert!(out.is_empty());
    }

    #[test]
    fn trusted_reserved_height_places_shell_and_apps_below_trusted_bar() {
        let mut policy =
            FullscreenPolicy::new(320, 96).with_trusted_reserved_height(DEFAULT_TRUSTED_BAR_HEIGHT);
        assert_eq!(policy.trusted_reserved_height(), DEFAULT_TRUSTED_BAR_HEIGHT);
        assert_eq!(policy.status_bar_height(), DEFAULT_STATUS_BAR_HEIGHT);

        let (s_app, s_shell) = (PolicySessionId(1), PolicySessionId(2));
        let (v_app, v_shell) = (PolicyViewId(10), PolicyViewId(20));
        let mut out = Vec::new();

        // Without a shell view, the app occupies (0, 24, 320, 72).
        policy.handle(
            PolicyEvent::ViewCreated {
                session: s_app,
                view: v_app,
                role: PolicyRole::Application,
            },
            &mut out,
        );
        assert_eq!(
            out[0],
            PolicyDecision::Place {
                view: v_app,
                output: PolicyOutputId(0),
                layer: PolicyLayer::Application,
                rect: PolicyRect::new(0, 24, 320, 72),
            }
        );

        // Creating a shell view places it at (0, 24, 320, 24) and shrinks the app to (0, 48, 320, 48).
        out.clear();
        policy.handle(
            PolicyEvent::ViewCreated {
                session: s_shell,
                view: v_shell,
                role: PolicyRole::Shell,
            },
            &mut out,
        );
        assert_eq!(
            out,
            vec![
                PolicyDecision::Place {
                    view: v_shell,
                    output: PolicyOutputId(0),
                    layer: PolicyLayer::Shell,
                    rect: PolicyRect::new(0, 24, 320, 24),
                },
                PolicyDecision::Place {
                    view: v_app,
                    output: PolicyOutputId(0),
                    layer: PolicyLayer::Application,
                    rect: PolicyRect::new(0, 48, 320, 48),
                },
            ]
        );

        // Removing the shell view restores the app to (0, 24, 320, 72), still clear of (0, 0, 320, 24).
        out.clear();
        policy.handle(
            PolicyEvent::ViewDestroyed {
                session: s_shell,
                view: v_shell,
            },
            &mut out,
        );
        assert_eq!(
            out,
            vec![PolicyDecision::Place {
                view: v_app,
                output: PolicyOutputId(0),
                layer: PolicyLayer::Application,
                rect: PolicyRect::new(0, 24, 320, 72),
            }]
        );
    }

    #[test]
    fn popup_anchoring_nested_depth_reposition_and_cascade_dismiss() {
        let mut policy = FullscreenPolicy::new(640, 360)
            .with_trusted_reserved_height(DEFAULT_TRUSTED_BAR_HEIGHT);
        let (s_app, s_shell) = (PolicySessionId(1), PolicySessionId(2));
        let (v_shell, v_app) = (PolicyViewId(1), PolicyViewId(10));
        let mut out = Vec::new();

        policy.handle(
            PolicyEvent::ViewCreated {
                session: s_shell,
                view: v_shell,
                role: PolicyRole::Shell,
            },
            &mut out,
        );
        policy.handle(
            PolicyEvent::ViewCreated {
                session: s_app,
                view: v_app,
                role: PolicyRole::Application,
            },
            &mut out,
        );
        // App area is (0, 48, 640, 312) below 24px trusted + 24px status bar.
        let app_rect = policy.view_rect(v_app).unwrap();
        assert_eq!(app_rect, PolicyRect::new(0, 48, 640, 312));

        // Nested popup chain up to MAX_POPUP_DEPTH (4) succeeds, each on Overlay
        // within parent/root bounds and taking keyboard focus.
        let popups = [
            PolicyViewId(101),
            PolicyViewId(102),
            PolicyViewId(103),
            PolicyViewId(104),
        ];
        let mut parent = v_app;
        for (idx, &pv) in popups.iter().enumerate() {
            out.clear();
            policy.handle(
                PolicyEvent::PopupCreated {
                    session: s_app,
                    view: pv,
                    parent,
                    anchor: PopupAnchor::new(PolicyRect::new(20, 10, 40, 16), 120, 80),
                },
                &mut out,
            );
            assert_eq!(policy.focused_view(), Some(pv));
            assert_eq!(policy.active_popup_count(), idx + 1);
            let placed = policy.view_rect(pv).unwrap();
            assert!(placed.lies_inside_rect(app_rect));
            assert!(!placed.intersects(PolicyRect::new(0, 0, 640, 24)));
            if idx > 0 {
                let p_rect = policy.view_rect(parent).unwrap();
                assert!(placed.touches_or_intersects(p_rect));
            }
            assert!(out.contains(&PolicyDecision::Place {
                view: pv,
                output: PolicyOutputId(0),
                layer: PolicyLayer::Overlay,
                rect: placed,
            }));
            assert!(out.contains(&PolicyDecision::SetFocus { view: Some(pv) }));
            parent = pv;
        }

        // Depth 5 exceeds MAX_POPUP_DEPTH and is rejected without mutating state.
        out.clear();
        let before = policy.clone();
        policy.handle(
            PolicyEvent::PopupCreated {
                session: s_app,
                view: PolicyViewId(105),
                parent: popups[3],
                anchor: PopupAnchor::new(PolicyRect::new(0, 0, 20, 20), 80, 40),
            },
            &mut out,
        );
        assert_eq!(
            out,
            vec![PolicyDecision::Reject {
                view: Some(PolicyViewId(105)),
                reason: PolicyRejectionReason::PopupDepthExceeded,
            }]
        );
        assert_eq!(policy, before);

        // Zero-size and cross-session popups are rejected cleanly.
        out.clear();
        policy.handle(
            PolicyEvent::PopupCreated {
                session: s_app,
                view: PolicyViewId(106),
                parent: v_app,
                anchor: PopupAnchor::new(PolicyRect::new(0, 0, 10, 10), 0, 40),
            },
            &mut out,
        );
        assert_eq!(
            out,
            vec![PolicyDecision::Reject {
                view: Some(PolicyViewId(106)),
                reason: PolicyRejectionReason::EmptyPopupSize,
            }]
        );

        out.clear();
        policy.handle(
            PolicyEvent::PopupCreated {
                session: s_shell,
                view: PolicyViewId(107),
                parent: v_app,
                anchor: PopupAnchor::new(PolicyRect::new(0, 0, 10, 10), 60, 40),
            },
            &mut out,
        );
        assert_eq!(
            out,
            vec![PolicyDecision::Reject {
                view: Some(PolicyViewId(107)),
                reason: PolicyRejectionReason::InvalidParent,
            }]
        );

        // Repositioning root popup cascades updated clamped placements to descendants.
        out.clear();
        policy.handle(
            PolicyEvent::PopupRepositioned {
                view: popups[0],
                anchor: PopupAnchor::new(PolicyRect::new(500, 220, 40, 20), 120, 80),
            },
            &mut out,
        );
        let placed_ids: Vec<PolicyViewId> = out
            .iter()
            .filter_map(|d| match *d {
                PolicyDecision::Place { view, .. } => Some(view),
                _ => None,
            })
            .collect();
        assert_eq!(placed_ids, popups.to_vec());
        for pair in popups.windows(2) {
            let pr = policy.view_rect(pair[0]).unwrap();
            let cr = policy.view_rect(pair[1]).unwrap();
            assert!(cr.lies_inside_rect(app_rect));
            assert!(cr.touches_or_intersects(pr));
        }

        // External focus transfer back to popups[1] dismisses popups[3] then popups[2].
        out.clear();
        policy.handle(
            PolicyEvent::FocusTransferred {
                view: Some(popups[1]),
            },
            &mut out,
        );
        assert_eq!(
            out,
            vec![
                PolicyDecision::Dismiss { view: popups[3] },
                PolicyDecision::Dismiss { view: popups[2] },
                PolicyDecision::Raise { view: popups[1] },
                PolicyDecision::SetFocus {
                    view: Some(popups[1]),
                },
            ]
        );
        assert_eq!(policy.active_popup_count(), 2);
        assert_eq!(policy.focused_view(), Some(popups[1]));

        // Destroying popups[0] cascades Dismiss(popups[1]) and returns focus to v_app.
        out.clear();
        policy.handle(
            PolicyEvent::ViewDestroyed {
                session: s_app,
                view: popups[0],
            },
            &mut out,
        );
        assert_eq!(
            out,
            vec![
                PolicyDecision::Dismiss { view: popups[1] },
                PolicyDecision::Raise { view: v_app },
                PolicyDecision::SetFocus { view: Some(v_app) },
            ]
        );
        assert_eq!(policy.active_popup_count(), 0);
        assert_eq!(policy.focused_view(), Some(v_app));

        // Opening a sibling popup on the same parent dismisses the previous popup
        // branch on focus loss, leaving only the new sibling active.
        let (sib_a, sib_b) = (PolicyViewId(201), PolicyViewId(202));
        policy.handle(
            PolicyEvent::PopupCreated {
                session: s_app,
                view: sib_a,
                parent: v_app,
                anchor: PopupAnchor::new(PolicyRect::new(10, 10, 20, 20), 80, 40),
            },
            &mut out,
        );
        out.clear();
        policy.handle(
            PolicyEvent::PopupCreated {
                session: s_app,
                view: sib_b,
                parent: v_app,
                anchor: PopupAnchor::new(PolicyRect::new(50, 10, 20, 20), 80, 40),
            },
            &mut out,
        );
        assert!(out.contains(&PolicyDecision::Dismiss { view: sib_a }));
        assert_eq!(policy.active_popup_count(), 1);
        assert_eq!(policy.focused_view(), Some(sib_b));
    }

    #[test]
    fn dialog_roles_modal_depth_limit_and_overlay_parent_rejection() {
        let mut policy = FullscreenPolicy::new(800, 480);
        let (s1, s2, s_shell) = (PolicySessionId(1), PolicySessionId(2), PolicySessionId(3));
        let (app1, app2, shell_bar, shell_ov) = (
            PolicyViewId(10),
            PolicyViewId(20),
            PolicyViewId(30),
            PolicyViewId(31),
        );
        let mut out = Vec::new();

        for (session, view, role) in [
            (s_shell, shell_bar, PolicyRole::Shell),
            (s1, app1, PolicyRole::Application),
            (s2, app2, PolicyRole::Application),
        ] {
            policy.handle(
                PolicyEvent::ViewCreated {
                    session,
                    view,
                    role,
                },
                &mut out,
            );
        }
        policy.handle(
            PolicyEvent::ShellOverlayCreated {
                session: s_shell,
                view: shell_ov,
                rect: Some(PolicyRect::new(100, 40, 200, 100)),
            },
            &mut out,
        );
        // Shell overlay does not steal focus or foreground.
        assert_eq!(policy.focused_view(), Some(app2));
        assert_eq!(policy.foreground_session(), Some(s2));

        // Open a popup on shell overlay to verify dialogs under overlay OR its child
        // popups are both rejected.
        let ov_popup = PolicyViewId(32);
        policy.handle(
            PolicyEvent::PopupCreated {
                session: s_shell,
                view: ov_popup,
                parent: shell_ov,
                anchor: PopupAnchor::new(PolicyRect::new(10, 10, 20, 20), 80, 40),
            },
            &mut out,
        );
        for (bad_sess, bad_parent) in [
            (s_shell, shell_bar),
            (s_shell, shell_ov),
            (s_shell, ov_popup),
            (s1, app2), // cross-session
            (s1, PolicyViewId(999)),
        ] {
            out.clear();
            let before = policy.clone();
            policy.handle(
                PolicyEvent::DialogCreated {
                    session: bad_sess,
                    view: PolicyViewId(500),
                    parent: Some(bad_parent),
                    modality: DialogModality::TaskModal,
                    requested_size: Some((200, 120)),
                },
                &mut out,
            );
            assert_eq!(
                out,
                vec![PolicyDecision::Reject {
                    view: Some(PolicyViewId(500)),
                    reason: PolicyRejectionReason::InvalidDialogParent,
                }]
            );
            assert_eq!(policy, before);
        }

        // Activate app1 before opening a popup on it so it is the focused task,
        // and verify dialog parented to an app popup is rejected too.
        policy.handle(PolicyEvent::ShellActivateView { view: app1 }, &mut out);
        let app_popup = PolicyViewId(11);
        policy.handle(
            PolicyEvent::PopupCreated {
                session: s1,
                view: app_popup,
                parent: app1,
                anchor: PopupAnchor::new(PolicyRect::new(10, 10, 20, 20), 80, 40),
            },
            &mut out,
        );
        out.clear();
        policy.handle(
            PolicyEvent::DialogCreated {
                session: s1,
                view: PolicyViewId(501),
                parent: Some(app_popup),
                modality: DialogModality::Modeless,
                requested_size: None,
            },
            &mut out,
        );
        assert_eq!(
            out,
            vec![PolicyDecision::Reject {
                view: Some(PolicyViewId(501)),
                reason: PolicyRejectionReason::InvalidDialogParent,
            }]
        );

        // Task-modal dialog depth 1 and 2 on app1 succeed on Layer::Application.
        let (dlg1, dlg2, dlg3) = (PolicyViewId(101), PolicyViewId(102), PolicyViewId(103));
        out.clear();
        policy.handle(
            PolicyEvent::DialogCreated {
                session: s1,
                view: dlg1,
                parent: Some(app1),
                modality: DialogModality::TaskModal,
                requested_size: Some((300, 180)),
            },
            &mut out,
        );
        assert!(out.contains(&PolicyDecision::Dismiss { view: app_popup }));
        assert!(out.iter().any(|d| matches!(
            *d,
            PolicyDecision::Place {
                view,
                layer: PolicyLayer::Application,
                ..
            } if view == dlg1
        )));
        assert_eq!(policy.modal_depth(app1), 1);
        assert_eq!(policy.focused_view(), Some(dlg1));

        out.clear();
        policy.handle(
            PolicyEvent::DialogCreated {
                session: s1,
                view: dlg2,
                parent: Some(dlg1),
                modality: DialogModality::TaskModal,
                requested_size: Some((220, 140)),
            },
            &mut out,
        );
        assert_eq!(policy.modal_depth(app1), MAX_MODAL_DEPTH);
        assert_eq!(policy.focused_view(), Some(dlg2));

        // Attempting modal depth 3 on app1 is rejected and preserves stack & focus.
        out.clear();
        let before = policy.clone();
        policy.handle(
            PolicyEvent::DialogCreated {
                session: s1,
                view: dlg3,
                parent: Some(dlg2),
                modality: DialogModality::TaskModal,
                requested_size: Some((180, 100)),
            },
            &mut out,
        );
        assert_eq!(
            out,
            vec![PolicyDecision::Reject {
                view: Some(dlg3),
                reason: PolicyRejectionReason::ModalDepthExceeded,
            }]
        );
        assert_eq!(policy, before);

        // Activating blocked parent app1 stays on topmost modal dlg2 (idempotent).
        out.clear();
        policy.handle(PolicyEvent::ShellActivateView { view: app1 }, &mut out);
        assert!(out.is_empty());
        assert_eq!(policy.focused_view(), Some(dlg2));

        // GlobalKey(Switch) is NEVER blocked by app1's task-modal dialogs: switches to app2.
        out.clear();
        policy.handle(
            PolicyEvent::GlobalKey {
                usage: HidUsage::new(0x07, 0x2B),
                kind: PolicyGlobalKey::Switch,
                time: MonoTime::from_nanos(100),
            },
            &mut out,
        );
        assert_eq!(policy.focused_view(), Some(app2));
        assert_eq!(policy.foreground_session(), Some(s2));

        // Switching back to app1 focuses its topmost modal dialog dlg2 (raising app1 then dlg2).
        out.clear();
        policy.handle(
            PolicyEvent::GlobalKey {
                usage: HidUsage::new(0x07, 0x2B),
                kind: PolicyGlobalKey::Switch,
                time: MonoTime::from_nanos(200),
            },
            &mut out,
        );
        assert_eq!(policy.focused_view(), Some(dlg2));
        assert_eq!(policy.foreground_session(), Some(s1));
        assert_eq!(
            out,
            vec![
                PolicyDecision::Raise { view: app1 },
                PolicyDecision::Raise { view: dlg2 },
                PolicyDecision::SetFocus { view: Some(dlg2) },
                PolicyDecision::SetForeground { session: Some(s1) },
            ]
        );

        // Closing dlg2 returns focus to dlg1; closing dlg1 returns focus to app1.
        out.clear();
        policy.handle(
            PolicyEvent::ViewDestroyed {
                session: s1,
                view: dlg2,
            },
            &mut out,
        );
        assert_eq!(policy.modal_depth(app1), 1);
        assert_eq!(policy.focused_view(), Some(dlg1));

        out.clear();
        policy.handle(
            PolicyEvent::ViewDestroyed {
                session: s1,
                view: dlg1,
            },
            &mut out,
        );
        assert_eq!(policy.modal_depth(app1), 0);
        assert_eq!(policy.focused_view(), Some(app1));

        // Modeless dialog does not block returning focus to parent app1.
        let modeless = PolicyViewId(104);
        policy.handle(
            PolicyEvent::DialogCreated {
                session: s1,
                view: modeless,
                parent: Some(app1),
                modality: DialogModality::Modeless,
                requested_size: Some((200, 120)),
            },
            &mut out,
        );
        assert_eq!(policy.focused_view(), Some(modeless));
        out.clear();
        policy.handle(PolicyEvent::ShellActivateView { view: app1 }, &mut out);
        assert_eq!(policy.focused_view(), Some(app1));
    }

    #[test]
    fn back_key_hierarchy_and_long_press_home_escape_hatch() {
        let mut policy = FullscreenPolicy::new(800, 480);
        let (s1, s2) = (PolicySessionId(1), PolicySessionId(2));
        let (app1, app2) = (PolicyViewId(10), PolicyViewId(20));
        let (p1, p2) = (PolicyViewId(30), PolicyViewId(31));
        let mut out = Vec::new();
        let back_usage = HidUsage::new(0x07, 0x29);

        policy.handle(
            PolicyEvent::ViewCreated {
                session: s1,
                view: app1,
                role: PolicyRole::Application,
            },
            &mut out,
        );
        policy.handle(
            PolicyEvent::ViewCreated {
                session: s2,
                view: app2,
                role: PolicyRole::Application,
            },
            &mut out,
        );
        policy.handle(
            PolicyEvent::NavigationDepthSet {
                view: app2,
                depth: 2,
            },
            &mut out,
        );
        policy.handle(
            PolicyEvent::PopupCreated {
                session: s2,
                view: p1,
                parent: app2,
                anchor: PopupAnchor::new(PolicyRect::new(10, 10, 20, 20), 100, 60),
            },
            &mut out,
        );
        policy.handle(
            PolicyEvent::PopupCreated {
                session: s2,
                view: p2,
                parent: p1,
                anchor: PopupAnchor::new(PolicyRect::new(10, 10, 20, 20), 80, 40),
            },
            &mut out,
        );

        // 1st Back: dismisses topmost popup p2, returns focus to p1.
        out.clear();
        policy.handle(
            PolicyEvent::GlobalKey {
                usage: back_usage,
                kind: PolicyGlobalKey::Back,
                time: MonoTime::from_nanos(10),
            },
            &mut out,
        );
        assert_eq!(
            out,
            vec![
                PolicyDecision::Dismiss { view: p2 },
                PolicyDecision::Raise { view: p1 },
                PolicyDecision::SetFocus { view: Some(p1) },
            ]
        );
        assert_eq!(policy.focused_view(), Some(p1));

        // 2nd Back: dismisses p1, returns focus to app2.
        out.clear();
        policy.handle(
            PolicyEvent::GlobalKey {
                usage: back_usage,
                kind: PolicyGlobalKey::Back,
                time: MonoTime::from_nanos(20),
            },
            &mut out,
        );
        assert_eq!(
            out,
            vec![
                PolicyDecision::Dismiss { view: p1 },
                PolicyDecision::Raise { view: app2 },
                PolicyDecision::SetFocus { view: Some(app2) },
            ]
        );
        assert_eq!(policy.focused_view(), Some(app2));

        // 3rd & 4th Back: steps back through navigation depth (2 -> 1 -> 0), never
        // rewriting Back into MRU task switching to app1.
        for t in [30, 40] {
            out.clear();
            policy.handle(
                PolicyEvent::GlobalKey {
                    usage: back_usage,
                    kind: PolicyGlobalKey::Back,
                    time: MonoTime::from_nanos(t),
                },
                &mut out,
            );
            assert_eq!(
                out,
                vec![PolicyDecision::Navigate {
                    action: NavigationAction::NavigateBack { focused: app2 },
                }]
            );
            assert_eq!(policy.focused_view(), Some(app2));
        }

        // 5th Back at depth 0: returns to home rather than switching to MRU app1.
        out.clear();
        policy.handle(
            PolicyEvent::GlobalKey {
                usage: back_usage,
                kind: PolicyGlobalKey::Back,
                time: MonoTime::from_nanos(50),
            },
            &mut out,
        );
        assert_eq!(
            out,
            vec![PolicyDecision::Navigate {
                action: NavigationAction::ReturnHome,
            }]
        );
        assert_eq!(policy.focused_view(), Some(app2));

        // Long-press Back bypasses open popups and navigation depth directly to home.
        policy.handle(
            PolicyEvent::NavigationDepthSet {
                view: app2,
                depth: 5,
            },
            &mut out,
        );
        policy.handle(
            PolicyEvent::PopupCreated {
                session: s2,
                view: p1,
                parent: app2,
                anchor: PopupAnchor::new(PolicyRect::new(10, 10, 20, 20), 100, 60),
            },
            &mut out,
        );
        out.clear();
        policy.handle(
            PolicyEvent::GlobalKey {
                usage: back_usage,
                kind: PolicyGlobalKey::BackLongPress,
                time: MonoTime::from_nanos(60),
            },
            &mut out,
        );
        assert_eq!(
            out,
            vec![
                PolicyDecision::Dismiss { view: p1 },
                PolicyDecision::Raise { view: app2 },
                PolicyDecision::SetFocus { view: Some(app2) },
                PolicyDecision::Navigate {
                    action: NavigationAction::ReturnHome,
                },
            ]
        );
        assert_eq!(policy.active_popup_count(), 0);
    }

    #[test]
    fn document_page_layout_slots_region_switching_and_fallback() {
        let mut policy = FullscreenPolicy::new(800, 480);
        let (s1, s2, s3) = (PolicySessionId(1), PolicySessionId(2), PolicySessionId(3));
        let (v1, v2, v3) = (PolicyViewId(10), PolicyViewId(20), PolicyViewId(30));
        let mut out = Vec::new();

        for (session, view) in [(s1, v1), (s2, v2), (s3, v3)] {
            policy.handle(
                PolicyEvent::ViewCreated {
                    session,
                    view,
                    role: PolicyRole::Application,
                },
                &mut out,
            );
        }

        // Without a document page layout, SwitchRegion is a no-op.
        out.clear();
        policy.handle(
            PolicyEvent::SwitchRegion {
                target: RegionTarget::Next,
            },
            &mut out,
        );
        assert!(out.is_empty());

        // Invalid page layouts (zero weight, duplicate view, trailing slot, unknown view) rejected.
        for bad in [
            PageLayoutSpec::new(
                PageSplit::Horizontal {
                    left_weight: 0,
                    right_weight: 1,
                },
                [Some(v1), Some(v2), None, None],
            ),
            PageLayoutSpec::new(
                PageSplit::Horizontal {
                    left_weight: 1,
                    right_weight: 1,
                },
                [Some(v1), Some(v1), None, None],
            ),
            PageLayoutSpec::new(
                PageSplit::Horizontal {
                    left_weight: 1,
                    right_weight: 1,
                },
                [Some(v1), Some(v2), Some(v3), None],
            ),
            PageLayoutSpec::new(
                PageSplit::Horizontal {
                    left_weight: 1,
                    right_weight: 1,
                },
                [Some(v1), Some(PolicyViewId(999)), None, None],
            ),
        ] {
            out.clear();
            policy.handle(PolicyEvent::PageLayoutSet { layout: Some(bad) }, &mut out);
            assert!(matches!(
                out.as_slice(),
                [PolicyDecision::Reject {
                    reason: PolicyRejectionReason::InvalidPageLayout,
                    ..
                }]
            ));
            assert_eq!(policy.page_layout(), None);
        }

        // Declare a 2-slot horizontal layout with v1 and v2 (v3 is undeclared).
        let layout = PageLayoutSpec::new(
            PageSplit::Horizontal {
                left_weight: 1,
                right_weight: 1,
            },
            [Some(v1), Some(v2), None, None],
        );
        out.clear();
        policy.handle(
            PolicyEvent::PageLayoutSet {
                layout: Some(layout),
            },
            &mut out,
        );
        assert_eq!(policy.page_layout(), Some(layout));
        let r1 = policy.view_rect(v1).unwrap();
        let r2 = policy.view_rect(v2).unwrap();
        assert_eq!(r1, PolicyRect::new(0, 0, 400, 480));
        assert_eq!(r2, PolicyRect::new(400, 0, 400, 480));
        assert!(!r1.intersects(r2));

        // Focus starts on undeclared v3; SwitchRegion(Next) enters slot 0 (v1),
        // next moves to slot 1 (v2), next wraps back to v1 (never touching undeclared v3).
        out.clear();
        policy.handle(
            PolicyEvent::SwitchRegion {
                target: RegionTarget::Next,
            },
            &mut out,
        );
        assert_eq!(policy.focused_view(), Some(v1));

        out.clear();
        policy.handle(
            PolicyEvent::GlobalKey {
                usage: HidUsage::new(0x07, 0x2B),
                kind: PolicyGlobalKey::RegionNext,
                time: MonoTime::from_nanos(10),
            },
            &mut out,
        );
        assert_eq!(policy.focused_view(), Some(v2));

        out.clear();
        policy.handle(
            PolicyEvent::SwitchRegion {
                target: RegionTarget::Next,
            },
            &mut out,
        );
        assert_eq!(policy.focused_view(), Some(v1));

        // Direct slot targeting focuses slot 1 (v2) even if a task-modal dialog lives on v2.
        let dlg2 = PolicyViewId(200);
        policy.handle(
            PolicyEvent::DialogCreated {
                session: s2,
                view: dlg2,
                parent: Some(v2),
                modality: DialogModality::TaskModal,
                requested_size: Some((200, 120)),
            },
            &mut out,
        );
        // Dialog on v2 is centered inside v2's slot rectangle, not overlapping v1.
        let d_rect = policy.view_rect(dlg2).unwrap();
        assert!(d_rect.lies_inside_rect(r2));
        assert!(!d_rect.intersects(r1));

        policy.handle(
            PolicyEvent::SwitchRegion {
                target: RegionTarget::Slot(PageSlotId(0)),
            },
            &mut out,
        );
        assert_eq!(policy.focused_view(), Some(v1));
        policy.handle(
            PolicyEvent::SwitchRegion {
                target: RegionTarget::Slot(PageSlotId(1)),
            },
            &mut out,
        );
        assert_eq!(policy.focused_view(), Some(dlg2));

        // Clearing document layout restores fullscreen app area for all views.
        out.clear();
        policy.handle(PolicyEvent::PageLayoutSet { layout: None }, &mut out);
        assert_eq!(policy.page_layout(), None);
        assert_eq!(policy.view_rect(v1), Some(PolicyRect::new(0, 0, 800, 480)));
        assert_eq!(policy.view_rect(v2), Some(PolicyRect::new(0, 0, 800, 480)));
    }

    #[test]
    fn destroying_slotted_parent_replaces_rerooted_dialog_and_popup() {
        let mut policy = FullscreenPolicy::new(800, 480);
        let (s1, s2) = (PolicySessionId(1), PolicySessionId(2));
        let (v1, v2, dlg, pop) = (
            PolicyViewId(10),
            PolicyViewId(20),
            PolicyViewId(30),
            PolicyViewId(40),
        );
        let mut out = Vec::new();

        for (session, view) in [(s1, v1), (s2, v2)] {
            policy.handle(
                PolicyEvent::ViewCreated {
                    session,
                    view,
                    role: PolicyRole::Application,
                },
                &mut out,
            );
        }
        policy.handle(
            PolicyEvent::PageLayoutSet {
                layout: Some(PageLayoutSpec::new(
                    PageSplit::Horizontal {
                        left_weight: 1,
                        right_weight: 1,
                    },
                    [Some(v1), Some(v2), None, None],
                )),
            },
            &mut out,
        );
        policy.handle(PolicyEvent::ShellActivateView { view: v1 }, &mut out);
        policy.handle(
            PolicyEvent::DialogCreated {
                session: s1,
                view: dlg,
                parent: Some(v1),
                modality: DialogModality::TaskModal,
                requested_size: Some((200, 120)),
            },
            &mut out,
        );
        policy.handle(
            PolicyEvent::PopupCreated {
                session: s1,
                view: pop,
                parent: dlg,
                anchor: PopupAnchor::new(PolicyRect::new(10, 10, 20, 20), 80, 40),
            },
            &mut out,
        );
        // Dialog initially centered in left half (0, 0, 400, 480) -> x = 100.
        assert_eq!(
            policy.view_rect(dlg),
            Some(PolicyRect::new(100, 180, 200, 120))
        );

        // Destroying v1 re-roots dlg to full app_rect (0, 0, 800, 480) -> x = 300,
        // emitting Place for both dlg and its child popup so server geometry stays aligned.
        out.clear();
        policy.handle(
            PolicyEvent::ViewDestroyed {
                session: s1,
                view: v1,
            },
            &mut out,
        );
        let expected_dlg = PolicyRect::new(300, 180, 200, 120);
        assert_eq!(policy.view_rect(dlg), Some(expected_dlg));
        assert!(out.contains(&PolicyDecision::Place {
            view: dlg,
            output: PolicyOutputId(0),
            layer: PolicyLayer::Application,
            rect: expected_dlg,
        }));
        let pop_rect = policy.view_rect(pop).unwrap();
        assert!(pop_rect.lies_inside_rect(expected_dlg));
        assert!(out.contains(&PolicyDecision::Place {
            view: pop,
            output: PolicyOutputId(0),
            layer: PolicyLayer::Overlay,
            rect: pop_rect,
        }));
    }

    #[test]
    fn modal_blocks_popups_and_modeless_dialogs_from_bypassing_modal_focus() {
        let mut policy = FullscreenPolicy::new(800, 480);
        let s1 = PolicySessionId(1);
        let (app1, dlg1, dlg2, mdlg) = (
            PolicyViewId(10),
            PolicyViewId(20),
            PolicyViewId(21),
            PolicyViewId(22),
        );
        let mut out = Vec::new();

        policy.handle(
            PolicyEvent::ViewCreated {
                session: s1,
                view: app1,
                role: PolicyRole::Application,
            },
            &mut out,
        );
        policy.handle(
            PolicyEvent::DialogCreated {
                session: s1,
                view: dlg1,
                parent: Some(app1),
                modality: DialogModality::TaskModal,
                requested_size: Some((300, 180)),
            },
            &mut out,
        );
        assert_eq!(policy.focused_view(), Some(dlg1));

        // Counterexample 1: popup parented to blocked app1 is rejected.
        out.clear();
        let before = policy.clone();
        policy.handle(
            PolicyEvent::PopupCreated {
                session: s1,
                view: PolicyViewId(30),
                parent: app1,
                anchor: PopupAnchor::new(PolicyRect::new(10, 10, 20, 20), 100, 60),
            },
            &mut out,
        );
        assert_eq!(
            out,
            vec![PolicyDecision::Reject {
                view: Some(PolicyViewId(30)),
                reason: PolicyRejectionReason::InvalidParent,
            }]
        );
        assert_eq!(policy, before);

        // Popup parented to topmost modal dlg1 (and a nested submenu on it) is allowed.
        let (p_top, p_sub) = (PolicyViewId(31), PolicyViewId(32));
        out.clear();
        policy.handle(
            PolicyEvent::PopupCreated {
                session: s1,
                view: p_top,
                parent: dlg1,
                anchor: PopupAnchor::new(PolicyRect::new(10, 10, 20, 20), 100, 60),
            },
            &mut out,
        );
        assert_eq!(policy.focused_view(), Some(p_top));
        policy.handle(
            PolicyEvent::PopupCreated {
                session: s1,
                view: p_sub,
                parent: p_top,
                anchor: PopupAnchor::new(PolicyRect::new(10, 10, 20, 20), 80, 40),
            },
            &mut out,
        );
        assert_eq!(policy.focused_view(), Some(p_sub));

        // Opening 2nd modal dlg2 dismisses popups and becomes topmost modal; now popup
        // parented to lower modal dlg1 is also rejected.
        policy.handle(
            PolicyEvent::DialogCreated {
                session: s1,
                view: dlg2,
                parent: Some(dlg1),
                modality: DialogModality::TaskModal,
                requested_size: Some((220, 140)),
            },
            &mut out,
        );
        assert_eq!(policy.focused_view(), Some(dlg2));

        out.clear();
        let before = policy.clone();
        policy.handle(
            PolicyEvent::PopupCreated {
                session: s1,
                view: PolicyViewId(33),
                parent: dlg1,
                anchor: PopupAnchor::new(PolicyRect::new(10, 10, 20, 20), 80, 40),
            },
            &mut out,
        );
        assert_eq!(
            out,
            vec![PolicyDecision::Reject {
                view: Some(PolicyViewId(33)),
                reason: PolicyRejectionReason::InvalidParent,
            }]
        );
        assert_eq!(policy, before);

        // Counterexample 2: modeless dialog created under app1 while dlg2 is modal is
        // placed below dlg2 without stealing focus (consistent with FocusTransferred).
        out.clear();
        policy.handle(
            PolicyEvent::DialogCreated {
                session: s1,
                view: mdlg,
                parent: Some(app1),
                modality: DialogModality::Modeless,
                requested_size: Some((240, 140)),
            },
            &mut out,
        );
        assert_eq!(policy.focused_view(), Some(dlg2));
        assert!(
            !out.iter()
                .any(|d| matches!(d, PolicyDecision::SetFocus { .. })),
            "modeless dialog must not steal focus from active task-modal dialog"
        );
        assert_eq!(out.last(), Some(&PolicyDecision::Raise { view: dlg2 }));
        out.clear();
        policy.handle(PolicyEvent::FocusTransferred { view: Some(mdlg) }, &mut out);
        assert!(out.is_empty());
        assert_eq!(policy.focused_view(), Some(dlg2));
    }

    #[test]
    fn background_task_cannot_steal_focus_via_popup_or_dialog() {
        let mut policy = FullscreenPolicy::new(800, 480);
        let (s1, s2) = (PolicySessionId(1), PolicySessionId(2));
        let (app1, app2, bg_dlg) = (PolicyViewId(10), PolicyViewId(20), PolicyViewId(30));
        let mut out = Vec::new();

        for (session, view) in [(s1, app1), (s2, app2)] {
            policy.handle(
                PolicyEvent::ViewCreated {
                    session,
                    view,
                    role: PolicyRole::Application,
                },
                &mut out,
            );
        }
        assert_eq!(policy.focused_view(), Some(app2));
        assert_eq!(policy.foreground_session(), Some(s2));

        // Background task s1 attempting PopupCreated on unfocused app1 is rejected.
        out.clear();
        let before = policy.clone();
        policy.handle(
            PolicyEvent::PopupCreated {
                session: s1,
                view: PolicyViewId(40),
                parent: app1,
                anchor: PopupAnchor::new(PolicyRect::new(10, 10, 20, 20), 100, 60),
            },
            &mut out,
        );
        assert_eq!(
            out,
            vec![PolicyDecision::Reject {
                view: Some(PolicyViewId(40)),
                reason: PolicyRejectionReason::ParentNotFocused,
            }]
        );
        assert_eq!(policy, before);

        // Background task s1 creating a task-modal dialog on app1 places it without
        // stealing focus or foreground from active app2, and keeps app2 raised on top.
        out.clear();
        policy.handle(
            PolicyEvent::DialogCreated {
                session: s1,
                view: bg_dlg,
                parent: Some(app1),
                modality: DialogModality::TaskModal,
                requested_size: Some((260, 160)),
            },
            &mut out,
        );
        assert_eq!(policy.focused_view(), Some(app2));
        assert_eq!(policy.foreground_session(), Some(s2));
        assert_eq!(policy.modal_depth(app1), 1);
        assert!(out.iter().any(|d| matches!(
            *d,
            PolicyDecision::Place {
                view,
                layer: PolicyLayer::Application,
                ..
            } if view == bg_dlg
        )));
        assert_eq!(out.last(), Some(&PolicyDecision::Raise { view: app2 }));
        assert!(!out.iter().any(|d| matches!(
            d,
            PolicyDecision::SetFocus { .. } | PolicyDecision::SetForeground { .. }
        )));

        // Switching to app1 later focuses its queued task-modal dialog bg_dlg.
        out.clear();
        policy.handle(PolicyEvent::ShellActivateView { view: app1 }, &mut out);
        assert_eq!(policy.focused_view(), Some(bg_dlg));
        assert_eq!(policy.foreground_session(), Some(s1));
    }

    #[test]
    fn background_dialog_does_not_steal_shell_popup_or_cleared_focus_and_raises_full_fg_group() {
        let mut policy = FullscreenPolicy::new(800, 480);
        let (s1, s2, s_shell) = (PolicySessionId(1), PolicySessionId(2), PolicySessionId(9));
        let (app1, app2, shell_bar, shell_pop) = (
            PolicyViewId(10),
            PolicyViewId(20),
            PolicyViewId(30),
            PolicyViewId(31),
        );
        let (fg_dlg1, fg_dlg2, bg_dlg1, bg_dlg2, standalone_dlg, bg_dlg3) = (
            PolicyViewId(40),
            PolicyViewId(41),
            PolicyViewId(50),
            PolicyViewId(51),
            PolicyViewId(60),
            PolicyViewId(61),
        );
        let mut out = Vec::new();

        policy.handle(
            PolicyEvent::ViewCreated {
                session: s_shell,
                view: shell_bar,
                role: PolicyRole::Shell,
            },
            &mut out,
        );
        for (session, view) in [(s1, app1), (s2, app2)] {
            policy.handle(
                PolicyEvent::ViewCreated {
                    session,
                    view,
                    role: PolicyRole::Application,
                },
                &mut out,
            );
        }
        // Build a two-dialog foreground task on app2 (fg_dlg1 -> fg_dlg2).
        policy.handle(
            PolicyEvent::DialogCreated {
                session: s2,
                view: fg_dlg1,
                parent: Some(app2),
                modality: DialogModality::TaskModal,
                requested_size: Some((300, 180)),
            },
            &mut out,
        );
        policy.handle(
            PolicyEvent::DialogCreated {
                session: s2,
                view: fg_dlg2,
                parent: Some(fg_dlg1),
                modality: DialogModality::TaskModal,
                requested_size: Some((220, 140)),
            },
            &mut out,
        );

        // Case 1: shell popup holds focus; background dialog on app1 must NOT dismiss
        // shell_pop or steal focus/foreground, and must raise app2's full dialog group.
        policy.handle(
            PolicyEvent::PopupCreated {
                session: s_shell,
                view: shell_pop,
                parent: shell_bar,
                anchor: PopupAnchor::new(PolicyRect::new(4, 4, 20, 12), 120, 20),
            },
            &mut out,
        );
        assert_eq!(policy.focused_view(), Some(shell_pop));
        assert_eq!(policy.foreground_session(), Some(s2));

        out.clear();
        policy.handle(
            PolicyEvent::DialogCreated {
                session: s1,
                view: bg_dlg1,
                parent: Some(app1),
                modality: DialogModality::TaskModal,
                requested_size: Some((240, 140)),
            },
            &mut out,
        );
        assert_eq!(policy.focused_view(), Some(shell_pop));
        assert_eq!(policy.foreground_session(), Some(s2));
        assert!(
            !out.iter().any(|d| matches!(
                d,
                PolicyDecision::Dismiss { .. }
                    | PolicyDecision::SetFocus { .. }
                    | PolicyDecision::SetForeground { .. }
            )),
            "background dialog must not dismiss shell popup or steal focus/foreground"
        );
        let raises: Vec<PolicyViewId> = out
            .iter()
            .filter_map(|d| match *d {
                PolicyDecision::Raise { view } => Some(view),
                _ => None,
            })
            .collect();
        assert_eq!(raises, vec![app2, fg_dlg1, fg_dlg2]);

        // Case 2: after FocusTransferred(None), focus is cleared; background dialog on
        // app1 must NOT steal focus/foreground and keeps app2's group raised.
        policy.handle(PolicyEvent::FocusTransferred { view: None }, &mut out);
        assert_eq!(policy.focused_view(), None);
        assert_eq!(policy.foreground_session(), Some(s2));

        out.clear();
        policy.handle(
            PolicyEvent::DialogCreated {
                session: s1,
                view: bg_dlg2,
                parent: Some(app1),
                modality: DialogModality::Modeless,
                requested_size: Some((200, 120)),
            },
            &mut out,
        );
        assert_eq!(policy.focused_view(), None);
        assert_eq!(policy.foreground_session(), Some(s2));
        assert!(!out.iter().any(|d| matches!(
            d,
            PolicyDecision::SetFocus { .. } | PolicyDecision::SetForeground { .. }
        )));
        let raises_cleared: Vec<PolicyViewId> = out
            .iter()
            .filter_map(|d| match *d {
                PolicyDecision::Raise { view } => Some(view),
                _ => None,
            })
            .collect();
        assert_eq!(raises_cleared, vec![app2, fg_dlg1, fg_dlg2]);

        // Case 3: standalone dialog (parent: None) is the foreground task; a background
        // dialog on app1 raises standalone_dlg above bg_dlg3 so it is never occluded.
        policy.handle(
            PolicyEvent::DialogCreated {
                session: s2,
                view: standalone_dlg,
                parent: None,
                modality: DialogModality::TaskModal,
                requested_size: Some((260, 160)),
            },
            &mut out,
        );
        assert_eq!(policy.focused_view(), Some(standalone_dlg));
        out.clear();
        policy.handle(
            PolicyEvent::DialogCreated {
                session: s1,
                view: bg_dlg3,
                parent: Some(app1),
                modality: DialogModality::Modeless,
                requested_size: Some((200, 120)),
            },
            &mut out,
        );
        assert_eq!(policy.focused_view(), Some(standalone_dlg));
        let raises_standalone: Vec<PolicyViewId> = out
            .iter()
            .filter_map(|d| match *d {
                PolicyDecision::Raise { view } => Some(view),
                _ => None,
            })
            .collect();
        assert_eq!(raises_standalone, vec![standalone_dlg]);
    }

    #[test]
    fn shell_overlays_always_remain_raised_above_application_popups() {
        let mut policy = FullscreenPolicy::new(800, 480);
        let (s_app, s_shell) = (PolicySessionId(1), PolicySessionId(2));
        let (app, ov1, ov2, p1, p2) = (
            PolicyViewId(10),
            PolicyViewId(20),
            PolicyViewId(21),
            PolicyViewId(30),
            PolicyViewId(31),
        );
        let mut out = Vec::new();

        policy.handle(
            PolicyEvent::ViewCreated {
                session: s_app,
                view: app,
                role: PolicyRole::Application,
            },
            &mut out,
        );
        for ov in [ov1, ov2] {
            policy.handle(
                PolicyEvent::ShellOverlayCreated {
                    session: s_shell,
                    view: ov,
                    rect: Some(PolicyRect::new(50, 50, 200, 100)),
                },
                &mut out,
            );
        }

        // Opening an application popup raises ov1 and ov2 after raising the popup.
        out.clear();
        policy.handle(
            PolicyEvent::PopupCreated {
                session: s_app,
                view: p1,
                parent: app,
                anchor: PopupAnchor::new(PolicyRect::new(10, 10, 20, 20), 120, 80),
            },
            &mut out,
        );
        let raises: Vec<PolicyViewId> = out
            .iter()
            .filter_map(|d| match *d {
                PolicyDecision::Raise { view } => Some(view),
                _ => None,
            })
            .collect();
        assert_eq!(raises, vec![p1, ov1, ov2]);

        // Nested submenu and returning focus to p1 via Back both re-raise ov1, ov2 above p1.
        policy.handle(
            PolicyEvent::PopupCreated {
                session: s_app,
                view: p2,
                parent: p1,
                anchor: PopupAnchor::new(PolicyRect::new(10, 10, 20, 20), 80, 40),
            },
            &mut out,
        );
        out.clear();
        policy.handle(
            PolicyEvent::GlobalKey {
                usage: HidUsage::new(0x07, 0x29),
                kind: PolicyGlobalKey::Back,
                time: MonoTime::from_nanos(10),
            },
            &mut out,
        );
        let raises_after_back: Vec<PolicyViewId> = out
            .iter()
            .filter_map(|d| match *d {
                PolicyDecision::Raise { view } => Some(view),
                _ => None,
            })
            .collect();
        assert_eq!(raises_after_back, vec![p1, ov1, ov2]);
    }

    #[test]
    fn unsplittable_page_layout_rejected_and_tiny_resize_falls_back_to_single_area() {
        let mut policy = FullscreenPolicy::new(1, 100);
        let (s1, s2) = (PolicySessionId(1), PolicySessionId(2));
        let (v1, v2) = (PolicyViewId(10), PolicyViewId(20));
        let mut out = Vec::new();

        for (session, view) in [(s1, v1), (s2, v2)] {
            policy.handle(
                PolicyEvent::ViewCreated {
                    session,
                    view,
                    role: PolicyRole::Application,
                },
                &mut out,
            );
        }

        // Width 1 cannot split horizontally -> rejected cleanly.
        let horiz = PageLayoutSpec::new(
            PageSplit::Horizontal {
                left_weight: 1,
                right_weight: 1,
            },
            [Some(v1), Some(v2), None, None],
        );
        out.clear();
        policy.handle(
            PolicyEvent::PageLayoutSet {
                layout: Some(horiz),
            },
            &mut out,
        );
        assert_eq!(
            out,
            vec![PolicyDecision::Reject {
                view: None,
                reason: PolicyRejectionReason::InvalidPageLayout,
            }]
        );
        assert_eq!(policy.page_layout(), None);

        // Configure valid 800x480 output, apply Horizontal layout, then shrink to 1x100:
        // page_layout falls back cleanly to None (single fullscreen area).
        policy.handle(
            PolicyEvent::OutputConfigured {
                output: PolicyOutputId(0),
                width: 800,
                height: 480,
            },
            &mut out,
        );
        policy.handle(
            PolicyEvent::PageLayoutSet {
                layout: Some(horiz),
            },
            &mut out,
        );
        assert_eq!(policy.page_layout(), Some(horiz));

        out.clear();
        policy.handle(
            PolicyEvent::OutputConfigured {
                output: PolicyOutputId(0),
                width: 1,
                height: 100,
            },
            &mut out,
        );
        assert_eq!(policy.page_layout(), None);
        assert_eq!(policy.view_rect(v1), Some(PolicyRect::new(0, 0, 1, 100)));
        assert_eq!(policy.view_rect(v2), Some(PolicyRect::new(0, 0, 1, 100)));
    }

    #[test]
    fn home_prev_four_slot_grid_standalone_dialog_dialog_back_and_shell_transfer() {
        let mut policy = FullscreenPolicy::new(800, 480);
        let (s1, s2, s3, s4, s_shell) = (
            PolicySessionId(1),
            PolicySessionId(2),
            PolicySessionId(3),
            PolicySessionId(4),
            PolicySessionId(9),
        );
        let (v1, v2, v3, v4, shell_bar) = (
            PolicyViewId(10),
            PolicyViewId(20),
            PolicyViewId(30),
            PolicyViewId(40),
            PolicyViewId(50),
        );
        let mut out = Vec::new();
        let usage = HidUsage::new(0x07, 0x29);

        policy.handle(
            PolicyEvent::ViewCreated {
                session: s_shell,
                view: shell_bar,
                role: PolicyRole::Shell,
            },
            &mut out,
        );
        for (session, view) in [(s1, v1), (s2, v2), (s3, v3), (s4, v4)] {
            policy.handle(
                PolicyEvent::ViewCreated {
                    session,
                    view,
                    role: PolicyRole::Application,
                },
                &mut out,
            );
        }

        // 4-slot Grid2x2 layout with forward/backward wrap-around and Slot(3).
        let grid = PageLayoutSpec::new(
            PageSplit::Grid2x2 {
                left_weight: 1,
                right_weight: 1,
                top_weight: 1,
                bottom_weight: 1,
            },
            [Some(v1), Some(v2), Some(v3), Some(v4)],
        );
        policy.handle(PolicyEvent::PageLayoutSet { layout: Some(grid) }, &mut out);
        assert_eq!(policy.focused_view(), Some(v4));

        // RegionPrev wraps v4 -> v3 -> v2 -> v1 -> v4.
        for (ev, expected) in [
            (
                PolicyEvent::GlobalKey {
                    usage,
                    kind: PolicyGlobalKey::RegionPrev,
                    time: MonoTime::from_nanos(10),
                },
                v3,
            ),
            (
                PolicyEvent::SwitchRegion {
                    target: RegionTarget::Prev,
                },
                v2,
            ),
            (
                PolicyEvent::SwitchRegion {
                    target: RegionTarget::Prev,
                },
                v1,
            ),
            (
                PolicyEvent::SwitchRegion {
                    target: RegionTarget::Prev,
                },
                v4,
            ),
            (
                PolicyEvent::SwitchRegion {
                    target: RegionTarget::Slot(PageSlotId(3)),
                },
                v4,
            ),
        ] {
            policy.handle(ev, &mut out);
            assert_eq!(policy.focused_view(), Some(expected));
        }

        // Home dismisses open popup, restores focus to parent, and emits ReturnHome.
        let pop = PolicyViewId(60);
        policy.handle(
            PolicyEvent::PopupCreated {
                session: s4,
                view: pop,
                parent: v4,
                anchor: PopupAnchor::new(PolicyRect::new(5, 5, 20, 20), 80, 40),
            },
            &mut out,
        );
        out.clear();
        policy.handle(
            PolicyEvent::GlobalKey {
                usage,
                kind: PolicyGlobalKey::Home,
                time: MonoTime::from_nanos(20),
            },
            &mut out,
        );
        assert_eq!(
            out,
            vec![
                PolicyDecision::Dismiss { view: pop },
                PolicyDecision::Raise { view: v4 },
                PolicyDecision::SetFocus { view: Some(v4) },
                PolicyDecision::Navigate {
                    action: NavigationAction::ReturnHome,
                },
            ]
        );

        // FocusTransferred(Some(shell_bar)) while popup on v4 is focused restores
        // focus to nearest surviving ancestor (v4) rather than an unrelated view.
        let pop2 = PolicyViewId(61);
        policy.handle(
            PolicyEvent::PopupCreated {
                session: s4,
                view: pop2,
                parent: v4,
                anchor: PopupAnchor::new(PolicyRect::new(5, 5, 20, 20), 80, 40),
            },
            &mut out,
        );
        out.clear();
        policy.handle(
            PolicyEvent::FocusTransferred {
                view: Some(shell_bar),
            },
            &mut out,
        );
        assert_eq!(
            out,
            vec![
                PolicyDecision::Dismiss { view: pop2 },
                PolicyDecision::Raise { view: v4 },
                PolicyDecision::SetFocus { view: Some(v4) },
            ]
        );

        // Standalone dialog (parent: None) roots at itself, tracks modal_depth up to 2,
        // rejects depth 3, and honors Back with NavigationDepthSet without closing itself.
        let (sd1, sd2, sd3) = (PolicyViewId(70), PolicyViewId(71), PolicyViewId(72));
        policy.handle(
            PolicyEvent::DialogCreated {
                session: s1,
                view: sd1,
                parent: None,
                modality: DialogModality::TaskModal,
                requested_size: Some((300, 180)),
            },
            &mut out,
        );
        assert_eq!(policy.focused_view(), Some(sd1));
        assert_eq!(policy.modal_depth(sd1), 1);

        policy.handle(
            PolicyEvent::DialogCreated {
                session: s1,
                view: sd2,
                parent: Some(sd1),
                modality: DialogModality::TaskModal,
                requested_size: Some((220, 140)),
            },
            &mut out,
        );
        assert_eq!(policy.focused_view(), Some(sd2));
        assert_eq!(policy.modal_depth(sd1), MAX_MODAL_DEPTH);

        out.clear();
        policy.handle(
            PolicyEvent::DialogCreated {
                session: s1,
                view: sd3,
                parent: Some(sd2),
                modality: DialogModality::TaskModal,
                requested_size: Some((160, 100)),
            },
            &mut out,
        );
        assert_eq!(
            out,
            vec![PolicyDecision::Reject {
                view: Some(sd3),
                reason: PolicyRejectionReason::ModalDepthExceeded,
            }]
        );

        // Back on focused dialog: depth 1 -> NavigateBack { focused: sd2 }, depth 0 -> ReturnHome.
        policy.handle(
            PolicyEvent::NavigationDepthSet {
                view: sd2,
                depth: 1,
            },
            &mut out,
        );
        out.clear();
        policy.handle(
            PolicyEvent::GlobalKey {
                usage,
                kind: PolicyGlobalKey::Back,
                time: MonoTime::from_nanos(30),
            },
            &mut out,
        );
        assert_eq!(
            out,
            vec![PolicyDecision::Navigate {
                action: NavigationAction::NavigateBack { focused: sd2 },
            }]
        );
        out.clear();
        policy.handle(
            PolicyEvent::GlobalKey {
                usage,
                kind: PolicyGlobalKey::Back,
                time: MonoTime::from_nanos(40),
            },
            &mut out,
        );
        assert_eq!(
            out,
            vec![PolicyDecision::Navigate {
                action: NavigationAction::ReturnHome,
            }]
        );
        assert_eq!(policy.focused_view(), Some(sd2));
    }

    #[test]
    fn shell_overlay_focus_transfer_blocks_app_popups_and_background_dialogs_and_restores_modal() {
        let mut policy = FullscreenPolicy::new(800, 480);
        let (s1, s2, s_shell) = (PolicySessionId(1), PolicySessionId(2), PolicySessionId(9));
        let (app1, app2, ov1, ov2) = (
            PolicyViewId(10),
            PolicyViewId(20),
            PolicyViewId(30),
            PolicyViewId(31),
        );
        let (app1_popup, bg_modal, bg_modeless) =
            (PolicyViewId(40), PolicyViewId(41), PolicyViewId(42));
        let mut out = Vec::new();

        for (session, view) in [(s1, app1), (s2, app2)] {
            policy.handle(
                PolicyEvent::ViewCreated {
                    session,
                    view,
                    role: PolicyRole::Application,
                },
                &mut out,
            );
        }
        // Activate app1 so app1 is the current focused opener while app2 is in MRU behind it.
        policy.handle(PolicyEvent::ShellActivateView { view: app1 }, &mut out);
        assert_eq!(policy.focused_view(), Some(app1));
        assert_eq!(policy.foreground_session(), Some(s1));

        // ShellOverlayCreated remains strictly non-focus-stealing.
        out.clear();
        policy.handle(
            PolicyEvent::ShellOverlayCreated {
                session: s_shell,
                view: ov1,
                rect: Some(PolicyRect::new(100, 40, 600, 320)),
            },
            &mut out,
        );
        assert_eq!(policy.focused_view(), Some(app1));
        assert_eq!(policy.foreground_session(), Some(s1));
        assert!(!out.iter().any(|d| matches!(
            d,
            PolicyDecision::SetFocus { .. } | PolicyDecision::SetForeground { .. }
        )));

        // Open an app popup on app1 before transferring focus to ov1: transferring focus
        // to ov1 dismisses the popup and remembers app1 as the surviving opener.
        policy.handle(
            PolicyEvent::PopupCreated {
                session: s1,
                view: app1_popup,
                parent: app1,
                anchor: PopupAnchor::new(PolicyRect::new(10, 10, 20, 20), 100, 60),
            },
            &mut out,
        );
        assert_eq!(policy.focused_view(), Some(app1_popup));

        out.clear();
        policy.handle(PolicyEvent::FocusTransferred { view: Some(ov1) }, &mut out);
        assert_eq!(policy.focused_view(), Some(ov1));
        assert_eq!(policy.foreground_session(), Some(s1));
        assert_eq!(
            out,
            vec![
                PolicyDecision::Dismiss { view: app1_popup },
                PolicyDecision::Raise { view: ov1 },
                PolicyDecision::SetFocus { view: Some(ov1) },
            ]
        );

        // Re-transferring focus to the already focused overlay is idempotent.
        out.clear();
        policy.handle(PolicyEvent::FocusTransferred { view: Some(ov1) }, &mut out);
        assert!(out.is_empty());

        // App PopupCreated while a ShellOverlay is focused is rejected with ParentNotFocused.
        out.clear();
        policy.handle(
            PolicyEvent::PopupCreated {
                session: s1,
                view: PolicyViewId(44),
                parent: app1,
                anchor: PopupAnchor::new(PolicyRect::new(10, 10, 20, 20), 80, 40),
            },
            &mut out,
        );
        assert_eq!(
            out,
            vec![PolicyDecision::Reject {
                view: Some(PolicyViewId(44)),
                reason: PolicyRejectionReason::ParentNotFocused,
            }]
        );
        assert_eq!(policy.focused_view(), Some(ov1));

        // Background TaskModal and Modeless parented app dialogs created while ov1
        // holds focus do not steal focus or foreground and keep ov1 raised.
        for (sess, view, parent, modality) in [
            (s1, bg_modal, Some(app1), DialogModality::TaskModal),
            (s2, bg_modeless, Some(app2), DialogModality::Modeless),
        ] {
            out.clear();
            policy.handle(
                PolicyEvent::DialogCreated {
                    session: sess,
                    view,
                    parent,
                    modality,
                    requested_size: Some((240, 140)),
                },
                &mut out,
            );
            assert_eq!(policy.focused_view(), Some(ov1));
            assert_eq!(policy.foreground_session(), Some(s1));
            assert!(
                !out.iter().any(|d| matches!(
                    d,
                    PolicyDecision::SetFocus { .. } | PolicyDecision::SetForeground { .. }
                )),
                "dialog {view:?} must not steal focus or foreground from shell overlay"
            );
            assert!(
                out.iter()
                    .any(|d| matches!(*d, PolicyDecision::Place { view: v, layer: PolicyLayer::Application, .. } if v == view)),
                "dialog {view:?} must still be placed on Application layer"
            );
            assert_eq!(
                out.last(),
                Some(&PolicyDecision::Raise { view: ov1 }),
                "focused shell overlay must stay raised after background dialog {view:?}"
            );
        }

        // Shell Overlay 1 -> Shell Overlay 2 handoff preserves original app1 opener.
        policy.handle(
            PolicyEvent::ShellOverlayCreated {
                session: s_shell,
                view: ov2,
                rect: Some(PolicyRect::new(140, 80, 520, 260)),
            },
            &mut out,
        );
        out.clear();
        policy.handle(PolicyEvent::FocusTransferred { view: Some(ov2) }, &mut out);
        assert_eq!(policy.focused_view(), Some(ov2));
        assert_eq!(policy.foreground_session(), Some(s1));
        assert_eq!(
            out,
            vec![
                PolicyDecision::Raise { view: ov2 },
                PolicyDecision::SetFocus { view: Some(ov2) },
            ]
        );

        // Destroying unfocused ov1 leaves ov2 focused and preserves opener.
        out.clear();
        policy.handle(
            PolicyEvent::ViewDestroyed {
                session: s_shell,
                view: ov1,
            },
            &mut out,
        );
        assert!(out.is_empty());
        assert_eq!(policy.focused_view(), Some(ov2));

        // Destroying focused ov2 restores focus to app1 redirected through effective_focus_for_view
        // onto app1's pending TaskModal dialog (bg_modal), keeping foreground on s1.
        out.clear();
        policy.handle(
            PolicyEvent::ViewDestroyed {
                session: s_shell,
                view: ov2,
            },
            &mut out,
        );
        assert_eq!(policy.focused_view(), Some(bg_modal));
        assert_eq!(policy.foreground_session(), Some(s1));
        assert_eq!(
            out,
            vec![
                PolicyDecision::Raise { view: app1 },
                PolicyDecision::Raise { view: bg_modal },
                PolicyDecision::SetFocus {
                    view: Some(bg_modal)
                },
            ]
        );
    }

    #[test]
    fn shell_overlay_focus_holder_lost_session_closed_and_dead_opener_mru_fallback() {
        let mut policy = FullscreenPolicy::new(800, 480);
        let (s1, s2, s_shell) = (PolicySessionId(1), PolicySessionId(2), PolicySessionId(9));
        let (app1, app2, ov1, ov2) = (
            PolicyViewId(10),
            PolicyViewId(20),
            PolicyViewId(30),
            PolicyViewId(31),
        );
        let mut out = Vec::new();

        for (session, view) in [(s1, app1), (s2, app2)] {
            policy.handle(
                PolicyEvent::ViewCreated {
                    session,
                    view,
                    role: PolicyRole::Application,
                },
                &mut out,
            );
        }
        policy.handle(
            PolicyEvent::ShellOverlayCreated {
                session: s_shell,
                view: ov1,
                rect: None,
            },
            &mut out,
        );

        // Focus ov1 from app2, then FocusHolderLost (e.g., hidden/demoted overlay) restores
        // app2 while keeping ov1 registered so it can be focused again.
        policy.handle(PolicyEvent::FocusTransferred { view: Some(ov1) }, &mut out);
        assert_eq!(policy.focused_view(), Some(ov1));
        out.clear();
        policy.handle(PolicyEvent::FocusHolderLost { previous: ov1 }, &mut out);
        assert_eq!(policy.focused_view(), Some(app2));
        assert_eq!(policy.foreground_session(), Some(s2));
        assert_eq!(
            out,
            vec![
                PolicyDecision::Raise { view: app2 },
                PolicyDecision::SetFocus { view: Some(app2) },
            ]
        );

        // Re-focus ov1, destroy its saved opener (app2) while ov1 is focused, then close
        // the shell session -> falls back cleanly via MRU to app1 and updates foreground to s1.
        policy.handle(PolicyEvent::FocusTransferred { view: Some(ov1) }, &mut out);
        assert_eq!(policy.focused_view(), Some(ov1));
        out.clear();
        policy.handle(
            PolicyEvent::ViewDestroyed {
                session: s2,
                view: app2,
            },
            &mut out,
        );
        assert_eq!(policy.focused_view(), Some(ov1));
        assert_eq!(policy.foreground_session(), Some(s1));

        out.clear();
        policy.handle(PolicyEvent::SessionClosed { session: s_shell }, &mut out);
        assert_eq!(policy.focused_view(), Some(app1));
        assert_eq!(policy.foreground_session(), Some(s1));
        assert_eq!(
            out,
            vec![
                PolicyDecision::Raise { view: app1 },
                PolicyDecision::SetFocus { view: Some(app1) },
            ]
        );

        // Switching away from a focused ShellOverlay via ShellActivateView or GlobalKey::Switch
        // clears pre_shell_overlay_focus so later destroying the unfocused overlay is a no-op.
        let app3 = PolicyViewId(21);
        policy.handle(
            PolicyEvent::ViewCreated {
                session: s2,
                view: app3,
                role: PolicyRole::Application,
            },
            &mut out,
        );
        policy.handle(
            PolicyEvent::ShellOverlayCreated {
                session: s_shell,
                view: ov2,
                rect: None,
            },
            &mut out,
        );
        policy.handle(PolicyEvent::FocusTransferred { view: Some(ov2) }, &mut out);
        assert_eq!(policy.focused_view(), Some(ov2));

        out.clear();
        policy.handle(PolicyEvent::ShellActivateView { view: app1 }, &mut out);
        assert_eq!(policy.focused_view(), Some(app1));
        assert_eq!(policy.foreground_session(), Some(s1));

        out.clear();
        policy.handle(
            PolicyEvent::ViewDestroyed {
                session: s_shell,
                view: ov2,
            },
            &mut out,
        );
        assert!(out.is_empty());
        assert_eq!(policy.focused_view(), Some(app1));
    }

    fn handle_event(policy: &mut FullscreenPolicy, event: PolicyEvent) -> Vec<PolicyDecision> {
        let mut out = Vec::new();
        policy.handle(event, &mut out);
        out
    }

    fn nested_dialog_overlay_fixture(width: u32, height: u32) -> FullscreenPolicy {
        let mut policy = FullscreenPolicy::new(width, height);
        let (s1, s_shell) = (PolicySessionId(1), PolicySessionId(9));
        let (app1, d0, d1, ov1, ov2) = (
            PolicyViewId(10),
            PolicyViewId(11),
            PolicyViewId(12),
            PolicyViewId(30),
            PolicyViewId(31),
        );
        handle_event(
            &mut policy,
            PolicyEvent::ViewCreated {
                session: s1,
                view: app1,
                role: PolicyRole::Application,
            },
        );
        handle_event(
            &mut policy,
            PolicyEvent::DialogCreated {
                session: s1,
                view: d0,
                parent: Some(app1),
                modality: DialogModality::Modeless,
                requested_size: Some((200, 100)),
            },
        );
        handle_event(
            &mut policy,
            PolicyEvent::DialogCreated {
                session: s1,
                view: d1,
                parent: Some(d0),
                modality: DialogModality::Modeless,
                requested_size: Some((200, 100)),
            },
        );
        assert_eq!(policy.focused_view(), Some(d1));
        for ov in [ov1, ov2] {
            handle_event(
                &mut policy,
                PolicyEvent::ShellOverlayCreated {
                    session: s_shell,
                    view: ov,
                    rect: Some(PolicyRect::new(100, 60, 400, 240)),
                },
            );
        }
        policy
    }

    #[test]
    fn shell_overlay_focus_transfer_to_shell_bar_restores_policy_focus() {
        let mut policy = FullscreenPolicy::new(800, 480);
        let (s1, s_shell) = (PolicySessionId(1), PolicySessionId(9));
        let (bar, app1, ov1, ov_popup) = (
            PolicyViewId(90),
            PolicyViewId(10),
            PolicyViewId(30),
            PolicyViewId(50),
        );
        handle_event(
            &mut policy,
            PolicyEvent::ViewCreated {
                session: s_shell,
                view: bar,
                role: PolicyRole::Shell,
            },
        );
        handle_event(
            &mut policy,
            PolicyEvent::ViewCreated {
                session: s1,
                view: app1,
                role: PolicyRole::Application,
            },
        );
        handle_event(
            &mut policy,
            PolicyEvent::ShellOverlayCreated {
                session: s_shell,
                view: ov1,
                rect: Some(PolicyRect::new(100, 60, 400, 240)),
            },
        );

        // Focusing the shell bar while an overlay holds focus restores policy focus
        // to the saved opener (emitting Raise + SetFocus so policy focus stays aligned
        // with external mirrors), so destroying the overlay later is a no-op.
        handle_event(
            &mut policy,
            PolicyEvent::FocusTransferred { view: Some(ov1) },
        );
        assert_eq!(policy.focused_view(), Some(ov1));
        let bar_decisions = handle_event(
            &mut policy,
            PolicyEvent::FocusTransferred { view: Some(bar) },
        );
        assert_eq!(
            bar_decisions,
            vec![
                PolicyDecision::Raise { view: app1 },
                PolicyDecision::SetFocus { view: Some(app1) },
            ]
        );
        assert_eq!(policy.focused_view(), Some(app1));

        // Same when focus was on a popup rooted on the shell overlay: the popup is dismissed
        // and policy focus returns to the opener.
        handle_event(
            &mut policy,
            PolicyEvent::FocusTransferred { view: Some(ov1) },
        );
        handle_event(
            &mut policy,
            PolicyEvent::PopupCreated {
                session: s_shell,
                view: ov_popup,
                parent: ov1,
                anchor: PopupAnchor::new(PolicyRect::new(110, 70, 20, 20), 80, 60),
            },
        );
        assert_eq!(policy.focused_view(), Some(ov_popup));
        let popup_to_bar = handle_event(
            &mut policy,
            PolicyEvent::FocusTransferred { view: Some(bar) },
        );
        assert_eq!(
            popup_to_bar,
            vec![
                PolicyDecision::Dismiss { view: ov_popup },
                PolicyDecision::Raise { view: app1 },
                PolicyDecision::SetFocus { view: Some(app1) },
            ]
        );
        assert_eq!(policy.focused_view(), Some(app1));

        // Destroying the unfocused overlay must not emit SetFocus.
        let destroy_ov = handle_event(
            &mut policy,
            PolicyEvent::ViewDestroyed {
                session: s_shell,
                view: ov1,
            },
        );
        assert!(destroy_ov.is_empty());
        assert_eq!(policy.focused_view(), Some(app1));
    }

    #[test]
    fn shell_overlay_background_app_view_does_not_steal_focus() {
        let mut policy = FullscreenPolicy::new(800, 480);
        let (s1, s2, s_shell) = (PolicySessionId(1), PolicySessionId(2), PolicySessionId(9));
        let (app1, app2, app3, ov1, ov_popup) = (
            PolicyViewId(10),
            PolicyViewId(20),
            PolicyViewId(21),
            PolicyViewId(30),
            PolicyViewId(50),
        );
        handle_event(
            &mut policy,
            PolicyEvent::ViewCreated {
                session: s1,
                view: app1,
                role: PolicyRole::Application,
            },
        );
        handle_event(
            &mut policy,
            PolicyEvent::ViewCreated {
                session: s2,
                view: app2,
                role: PolicyRole::Application,
            },
        );
        handle_event(&mut policy, PolicyEvent::ShellActivateView { view: app1 });
        handle_event(
            &mut policy,
            PolicyEvent::ShellOverlayCreated {
                session: s_shell,
                view: ov1,
                rect: Some(PolicyRect::new(100, 60, 400, 240)),
            },
        );
        handle_event(
            &mut policy,
            PolicyEvent::FocusTransferred { view: Some(ov1) },
        );
        assert_eq!(policy.focused_view(), Some(ov1));
        assert_eq!(policy.foreground_session(), Some(s1));

        // Creating a new AppView while the shell overlay is focused places it without stealing
        // focus or foreground, keeps the overlay raised, and remembers the new view as opener.
        let decisions = handle_event(
            &mut policy,
            PolicyEvent::ViewCreated {
                session: s2,
                view: app3,
                role: PolicyRole::Application,
            },
        );
        assert_eq!(policy.focused_view(), Some(ov1));
        assert_eq!(policy.foreground_session(), Some(s1));
        assert!(
            !decisions.iter().any(|d| matches!(
                d,
                PolicyDecision::SetFocus { .. }
                    | PolicyDecision::SetForeground { .. }
                    | PolicyDecision::Dismiss { .. }
            )),
            "background AppView must not steal focus, foreground, or dismiss overlay popups"
        );
        assert!(decisions.iter().any(|d| matches!(
            *d,
            PolicyDecision::Place {
                view,
                layer: PolicyLayer::Application,
                ..
            } if view == app3
        )));
        assert_eq!(decisions.last(), Some(&PolicyDecision::Raise { view: ov1 }));

        // Also preserve an overlay-rooted popup when another background AppView appears.
        let app4 = PolicyViewId(22);
        handle_event(
            &mut policy,
            PolicyEvent::PopupCreated {
                session: s_shell,
                view: ov_popup,
                parent: ov1,
                anchor: PopupAnchor::new(PolicyRect::new(110, 70, 20, 20), 80, 60),
            },
        );
        assert_eq!(policy.focused_view(), Some(ov_popup));
        let popup_decisions = handle_event(
            &mut policy,
            PolicyEvent::ViewCreated {
                session: s2,
                view: app4,
                role: PolicyRole::Application,
            },
        );
        assert_eq!(policy.focused_view(), Some(ov_popup));
        assert_eq!(policy.foreground_session(), Some(s1));
        assert!(!popup_decisions.iter().any(|d| matches!(
            d,
            PolicyDecision::SetFocus { .. }
                | PolicyDecision::SetForeground { .. }
                | PolicyDecision::Dismiss { .. }
        )));
        assert_eq!(
            &popup_decisions[popup_decisions.len() - 2..],
            &[
                PolicyDecision::Raise { view: ov1 },
                PolicyDecision::Raise { view: ov_popup },
            ]
        );

        // Closing the overlay focuses the newly created AppView and updates foreground.
        handle_event(
            &mut policy,
            PolicyEvent::ViewDestroyed {
                session: s_shell,
                view: ov1,
            },
        );
        assert_eq!(policy.focused_view(), Some(app4));
        assert_eq!(policy.foreground_session(), Some(s2));
    }

    #[test]
    fn shell_overlay_restore_keeps_modeless_dialog_above_root_app() {
        let mut policy = FullscreenPolicy::new(800, 480);
        let (s1, s_shell) = (PolicySessionId(1), PolicySessionId(9));
        let (app1, dlg, ov1) = (PolicyViewId(10), PolicyViewId(41), PolicyViewId(30));
        handle_event(
            &mut policy,
            PolicyEvent::ViewCreated {
                session: s1,
                view: app1,
                role: PolicyRole::Application,
            },
        );
        handle_event(
            &mut policy,
            PolicyEvent::ShellOverlayCreated {
                session: s_shell,
                view: ov1,
                rect: Some(PolicyRect::new(100, 60, 400, 240)),
            },
        );
        handle_event(
            &mut policy,
            PolicyEvent::FocusTransferred { view: Some(ov1) },
        );
        handle_event(
            &mut policy,
            PolicyEvent::DialogCreated {
                session: s1,
                view: dlg,
                parent: Some(app1),
                modality: DialogModality::Modeless,
                requested_size: Some((200, 100)),
            },
        );
        let decisions = handle_event(
            &mut policy,
            PolicyEvent::ViewDestroyed {
                session: s_shell,
                view: ov1,
            },
        );
        assert_eq!(policy.focused_view(), Some(app1));
        let last_raise_app = decisions
            .iter()
            .rposition(|d| *d == PolicyDecision::Raise { view: app1 });
        let last_raise_dlg = decisions
            .iter()
            .rposition(|d| *d == PolicyDecision::Raise { view: dlg });
        assert!(
            last_raise_app.is_some() && last_raise_dlg > last_raise_app,
            "restoring the opener must keep its modeless dialog raised above the root app: {decisions:?}"
        );
    }

    #[test]
    fn shell_overlay_switch_back_and_switch_region_use_opener_context() {
        let (s1, s2, s_shell) = (PolicySessionId(1), PolicySessionId(2), PolicySessionId(9));
        let (app1, app2, app3, ov1, ov_popup) = (
            PolicyViewId(10),
            PolicyViewId(20),
            PolicyViewId(22),
            PolicyViewId(30),
            PolicyViewId(50),
        );

        let build = || {
            let mut policy = FullscreenPolicy::new(800, 480);
            for (session, view) in [(s1, app1), (s2, app2), (s2, app3)] {
                handle_event(
                    &mut policy,
                    PolicyEvent::ViewCreated {
                        session,
                        view,
                        role: PolicyRole::Application,
                    },
                );
            }
            handle_event(&mut policy, PolicyEvent::ShellActivateView { view: app2 });
            handle_event(
                &mut policy,
                PolicyEvent::NavigationDepthSet {
                    view: app2,
                    depth: 2,
                },
            );
            handle_event(
                &mut policy,
                PolicyEvent::ShellOverlayCreated {
                    session: s_shell,
                    view: ov1,
                    rect: Some(PolicyRect::new(100, 60, 400, 240)),
                },
            );
            handle_event(
                &mut policy,
                PolicyEvent::FocusTransferred { view: Some(ov1) },
            );
            policy
        };

        // 1. GlobalKey::Switch advances from opener app2 -> app3 (not first task app1).
        let mut p_switch = build();
        handle_event(
            &mut p_switch,
            PolicyEvent::GlobalKey {
                usage: HidUsage::new(0x07, 0x2B),
                kind: PolicyGlobalKey::Switch,
                time: MonoTime::from_nanos(1),
            },
        );
        assert_eq!(p_switch.focused_view(), Some(app3));

        // Also when focus is on a popup rooted on the shell overlay.
        let mut p_switch_popup = build();
        handle_event(
            &mut p_switch_popup,
            PolicyEvent::PopupCreated {
                session: s_shell,
                view: ov_popup,
                parent: ov1,
                anchor: PopupAnchor::new(PolicyRect::new(110, 70, 20, 20), 80, 60),
            },
        );
        handle_event(
            &mut p_switch_popup,
            PolicyEvent::GlobalKey {
                usage: HidUsage::new(0x07, 0x2B),
                kind: PolicyGlobalKey::Switch,
                time: MonoTime::from_nanos(2),
            },
        );
        assert_eq!(p_switch_popup.focused_view(), Some(app3));

        // 2. GlobalKey::Back resolves nav depth on opener app2 -> NavigateBack { focused: app2 }.
        let mut p_back = build();
        let back_decisions = handle_event(
            &mut p_back,
            PolicyEvent::GlobalKey {
                usage: HidUsage::new(0x0C, 0x224),
                kind: PolicyGlobalKey::Back,
                time: MonoTime::from_nanos(3),
            },
        );
        assert_eq!(
            back_decisions,
            vec![PolicyDecision::Navigate {
                action: NavigationAction::NavigateBack { focused: app2 },
            }]
        );

        // 3. SwitchRegion (Next and Prev) operates relative to opener app2's slot.
        let layout = PageLayoutSpec::new(
            PageSplit::Horizontal {
                left_weight: 1,
                right_weight: 1,
            },
            [Some(app1), Some(app2), None, None],
        );
        let mut p_region_next = build();
        handle_event(
            &mut p_region_next,
            PolicyEvent::PageLayoutSet {
                layout: Some(layout),
            },
        );
        handle_event(
            &mut p_region_next,
            PolicyEvent::SwitchRegion {
                target: RegionTarget::Next,
            },
        );
        assert_eq!(p_region_next.focused_view(), Some(app1));

        let three_slot_layout = PageLayoutSpec::new(
            PageSplit::LeftAndRightStack {
                left_weight: 2,
                right_weight: 1,
                right_top_weight: 1,
                right_bottom_weight: 1,
            },
            [Some(app1), Some(app2), Some(app3), None],
        );
        let mut p_three_next = build();
        handle_event(
            &mut p_three_next,
            PolicyEvent::PageLayoutSet {
                layout: Some(three_slot_layout),
            },
        );
        handle_event(
            &mut p_three_next,
            PolicyEvent::SwitchRegion {
                target: RegionTarget::Next,
            },
        );
        assert_eq!(p_three_next.focused_view(), Some(app3));

        let mut p_three_prev = build();
        handle_event(
            &mut p_three_prev,
            PolicyEvent::PageLayoutSet {
                layout: Some(three_slot_layout),
            },
        );
        handle_event(
            &mut p_three_prev,
            PolicyEvent::SwitchRegion {
                target: RegionTarget::Prev,
            },
        );
        assert_eq!(p_three_prev.focused_view(), Some(app1));
    }

    #[test]
    fn shell_overlay_child_popup_destroy_returns_focus_to_overlay() {
        let mut policy = FullscreenPolicy::new(800, 480);
        let (s1, s2, s_shell) = (PolicySessionId(1), PolicySessionId(2), PolicySessionId(9));
        let (app1, app2, ov1, popup) = (
            PolicyViewId(10),
            PolicyViewId(20),
            PolicyViewId(30),
            PolicyViewId(50),
        );
        handle_event(
            &mut policy,
            PolicyEvent::ViewCreated {
                session: s1,
                view: app1,
                role: PolicyRole::Application,
            },
        );
        handle_event(
            &mut policy,
            PolicyEvent::ViewCreated {
                session: s2,
                view: app2,
                role: PolicyRole::Application,
            },
        );
        handle_event(&mut policy, PolicyEvent::ShellActivateView { view: app1 });
        handle_event(
            &mut policy,
            PolicyEvent::ShellOverlayCreated {
                session: s_shell,
                view: ov1,
                rect: Some(PolicyRect::new(100, 60, 400, 240)),
            },
        );
        handle_event(
            &mut policy,
            PolicyEvent::FocusTransferred { view: Some(ov1) },
        );
        handle_event(
            &mut policy,
            PolicyEvent::PopupCreated {
                session: s_shell,
                view: popup,
                parent: ov1,
                anchor: PopupAnchor::new(PolicyRect::new(110, 70, 20, 20), 80, 60),
            },
        );
        assert_eq!(policy.focused_view(), Some(popup));

        let decisions = handle_event(
            &mut policy,
            PolicyEvent::ViewDestroyed {
                session: s_shell,
                view: popup,
            },
        );
        assert_eq!(policy.focused_view(), Some(ov1));
        assert_eq!(
            decisions,
            vec![
                PolicyDecision::Raise { view: ov1 },
                PolicyDecision::SetFocus { view: Some(ov1) },
            ]
        );

        // Saved opener must remain intact after the child popup closes.
        handle_event(
            &mut policy,
            PolicyEvent::ViewDestroyed {
                session: s_shell,
                view: ov1,
            },
        );
        assert_eq!(policy.focused_view(), Some(app1));
    }

    #[test]
    fn shell_overlay_destroyed_dialog_opener_reparents_to_parent_dialog() {
        let mut policy = nested_dialog_overlay_fixture(800, 480);
        let (s1, s_shell) = (PolicySessionId(1), PolicySessionId(9));
        let (d0, d1, ov1) = (PolicyViewId(11), PolicyViewId(12), PolicyViewId(30));
        handle_event(
            &mut policy,
            PolicyEvent::FocusTransferred { view: Some(ov1) },
        );
        handle_event(
            &mut policy,
            PolicyEvent::ViewDestroyed {
                session: s1,
                view: d1,
            },
        );
        assert_eq!(policy.focused_view(), Some(ov1));
        handle_event(
            &mut policy,
            PolicyEvent::ViewDestroyed {
                session: s_shell,
                view: ov1,
            },
        );
        assert_eq!(policy.focused_view(), Some(d0));
    }

    #[test]
    fn shell_overlay_popup_to_second_overlay_handoff_preserves_opener() {
        let mut policy = nested_dialog_overlay_fixture(800, 480);
        let (s1, s_shell) = (PolicySessionId(1), PolicySessionId(9));
        let (d0, d1, ov1, ov2, popup) = (
            PolicyViewId(11),
            PolicyViewId(12),
            PolicyViewId(30),
            PolicyViewId(31),
            PolicyViewId(50),
        );
        handle_event(
            &mut policy,
            PolicyEvent::FocusTransferred { view: Some(ov1) },
        );
        handle_event(
            &mut policy,
            PolicyEvent::PopupCreated {
                session: s_shell,
                view: popup,
                parent: ov1,
                anchor: PopupAnchor::new(PolicyRect::new(110, 70, 20, 20), 80, 60),
            },
        );
        assert_eq!(policy.focused_view(), Some(popup));
        handle_event(
            &mut policy,
            PolicyEvent::FocusTransferred { view: Some(ov2) },
        );
        handle_event(
            &mut policy,
            PolicyEvent::ViewDestroyed {
                session: s1,
                view: d1,
            },
        );
        handle_event(
            &mut policy,
            PolicyEvent::ViewDestroyed {
                session: s_shell,
                view: ov2,
            },
        );
        assert_eq!(policy.focused_view(), Some(d0));
    }

    #[test]
    fn shell_overlay_focus_transferred_to_overlay_popup_preserves_opener() {
        let mut policy = nested_dialog_overlay_fixture(800, 480);
        let (s1, s_shell) = (PolicySessionId(1), PolicySessionId(9));
        let (d0, d1, ov1, popup) = (
            PolicyViewId(11),
            PolicyViewId(12),
            PolicyViewId(30),
            PolicyViewId(50),
        );
        handle_event(
            &mut policy,
            PolicyEvent::FocusTransferred { view: Some(ov1) },
        );
        handle_event(
            &mut policy,
            PolicyEvent::PopupCreated {
                session: s_shell,
                view: popup,
                parent: ov1,
                anchor: PopupAnchor::new(PolicyRect::new(110, 70, 20, 20), 80, 60),
            },
        );
        handle_event(
            &mut policy,
            PolicyEvent::FocusTransferred { view: Some(popup) },
        );
        assert_eq!(policy.focused_view(), Some(popup));
        handle_event(
            &mut policy,
            PolicyEvent::ViewDestroyed {
                session: s1,
                view: d1,
            },
        );
        handle_event(
            &mut policy,
            PolicyEvent::ViewDestroyed {
                session: s_shell,
                view: ov1,
            },
        );
        assert_eq!(policy.focused_view(), Some(d0));
    }

    #[test]
    fn shell_overlay_popup_creation_preserves_opener() {
        let mut policy = nested_dialog_overlay_fixture(800, 480);
        let (s1, s_shell) = (PolicySessionId(1), PolicySessionId(9));
        let (d0, d1, ov1, popup) = (
            PolicyViewId(11),
            PolicyViewId(12),
            PolicyViewId(30),
            PolicyViewId(50),
        );
        handle_event(
            &mut policy,
            PolicyEvent::FocusTransferred { view: Some(ov1) },
        );
        handle_event(
            &mut policy,
            PolicyEvent::PopupCreated {
                session: s_shell,
                view: popup,
                parent: ov1,
                anchor: PopupAnchor::new(PolicyRect::new(110, 70, 20, 20), 80, 60),
            },
        );
        assert_eq!(policy.focused_view(), Some(popup));
        handle_event(
            &mut policy,
            PolicyEvent::ViewDestroyed {
                session: s1,
                view: d1,
            },
        );
        handle_event(
            &mut policy,
            PolicyEvent::ViewDestroyed {
                session: s_shell,
                view: ov1,
            },
        );
        assert_eq!(policy.focused_view(), Some(d0));
    }

    #[test]
    fn shell_overlay_app_popup_opener_saved_as_ancestor_dialog() {
        let mut policy = nested_dialog_overlay_fixture(800, 480);
        let (s1, s_shell) = (PolicySessionId(1), PolicySessionId(9));
        let (d0, d1, ov1, app_popup) = (
            PolicyViewId(11),
            PolicyViewId(12),
            PolicyViewId(30),
            PolicyViewId(60),
        );
        handle_event(
            &mut policy,
            PolicyEvent::PopupCreated {
                session: s1,
                view: app_popup,
                parent: d1,
                anchor: PopupAnchor::new(PolicyRect::new(300, 210, 20, 20), 80, 40),
            },
        );
        assert_eq!(policy.focused_view(), Some(app_popup));
        handle_event(
            &mut policy,
            PolicyEvent::FocusTransferred { view: Some(ov1) },
        );
        handle_event(
            &mut policy,
            PolicyEvent::ViewDestroyed {
                session: s1,
                view: d1,
            },
        );
        handle_event(
            &mut policy,
            PolicyEvent::ViewDestroyed {
                session: s_shell,
                view: ov1,
            },
        );
        assert_eq!(policy.focused_view(), Some(d0));
    }

    #[test]
    fn shell_overlay_session_closed_with_overlay_popup_focus_restores_opener() {
        let mut policy = nested_dialog_overlay_fixture(800, 480);
        let (s1, s_shell) = (PolicySessionId(1), PolicySessionId(9));
        let (d0, d1, ov1, popup) = (
            PolicyViewId(11),
            PolicyViewId(12),
            PolicyViewId(30),
            PolicyViewId(50),
        );
        handle_event(
            &mut policy,
            PolicyEvent::FocusTransferred { view: Some(ov1) },
        );
        handle_event(
            &mut policy,
            PolicyEvent::PopupCreated {
                session: s_shell,
                view: popup,
                parent: ov1,
                anchor: PopupAnchor::new(PolicyRect::new(110, 70, 20, 20), 80, 60),
            },
        );
        handle_event(
            &mut policy,
            PolicyEvent::ViewDestroyed {
                session: s1,
                view: d1,
            },
        );
        handle_event(&mut policy, PolicyEvent::SessionClosed { session: s_shell });
        assert_eq!(policy.focused_view(), Some(d0));
    }

    #[test]
    fn shell_overlay_focus_holder_lost_restores_reparented_opener() {
        let mut policy = nested_dialog_overlay_fixture(800, 480);
        let s1 = PolicySessionId(1);
        let (d0, d1, ov1) = (PolicyViewId(11), PolicyViewId(12), PolicyViewId(30));
        handle_event(
            &mut policy,
            PolicyEvent::FocusTransferred { view: Some(ov1) },
        );
        handle_event(
            &mut policy,
            PolicyEvent::ViewDestroyed {
                session: s1,
                view: d1,
            },
        );
        handle_event(&mut policy, PolicyEvent::FocusHolderLost { previous: ov1 });
        assert_eq!(policy.focused_view(), Some(d0));
    }

    #[test]
    fn shell_overlay_focus_holder_lost_on_opener_dialog_reparents() {
        let mut policy = nested_dialog_overlay_fixture(800, 480);
        let s_shell = PolicySessionId(9);
        let (d0, d1, ov1) = (PolicyViewId(11), PolicyViewId(12), PolicyViewId(30));
        handle_event(
            &mut policy,
            PolicyEvent::FocusTransferred { view: Some(ov1) },
        );
        handle_event(&mut policy, PolicyEvent::FocusHolderLost { previous: d1 });
        assert_eq!(policy.focused_view(), Some(ov1));
        handle_event(
            &mut policy,
            PolicyEvent::ViewDestroyed {
                session: s_shell,
                view: ov1,
            },
        );
        assert_eq!(policy.focused_view(), Some(d0));
    }

    #[test]
    fn shell_overlay_output_revalidation_raises_focused_overlay() {
        let mut policy = FullscreenPolicy::new(0, 0);
        let (s1, s_shell) = (PolicySessionId(1), PolicySessionId(9));
        let (app1, ov1, ov2) = (PolicyViewId(10), PolicyViewId(30), PolicyViewId(31));
        handle_event(
            &mut policy,
            PolicyEvent::ViewCreated {
                session: s1,
                view: app1,
                role: PolicyRole::Application,
            },
        );
        for ov in [ov1, ov2] {
            handle_event(
                &mut policy,
                PolicyEvent::ShellOverlayCreated {
                    session: s_shell,
                    view: ov,
                    rect: Some(PolicyRect::new(100, 60, 400, 240)),
                },
            );
        }
        handle_event(
            &mut policy,
            PolicyEvent::FocusTransferred { view: Some(ov1) },
        );
        let decisions = handle_event(
            &mut policy,
            PolicyEvent::OutputConfigured {
                output: PolicyOutputId(0),
                width: 800,
                height: 480,
            },
        );
        assert_eq!(decisions.last(), Some(&PolicyDecision::Raise { view: ov1 }));
    }

    #[test]
    fn shell_status_bar_height_changed_repositions_app_views_below_bar() {
        let reserved_top = 24;
        let mut policy = FullscreenPolicy::new(800, 480).with_trusted_reserved_height(reserved_top);
        let (s1, s_shell) = (PolicySessionId(1), PolicySessionId(9));
        let (app1, bar) = (PolicyViewId(10), PolicyViewId(90));

        // Before any shell view exists, updating status bar height stores the value without re-placing.
        handle_event(
            &mut policy,
            PolicyEvent::ViewCreated {
                session: s1,
                view: app1,
                role: PolicyRole::Application,
            },
        );
        let no_shell_decisions = handle_event(
            &mut policy,
            PolicyEvent::ShellStatusBarHeightChanged { height: 24 },
        );
        assert!(no_shell_decisions.is_empty());
        assert_eq!(policy.status_bar_height(), 24);

        // Once a status-bar shell view exists, resizing it from 24 to 39 repositions app views
        // strictly below reserved_top + new_height.
        handle_event(
            &mut policy,
            PolicyEvent::ViewCreated {
                session: s_shell,
                view: bar,
                role: PolicyRole::Shell,
            },
        );
        assert_eq!(
            policy.view_rect(app1),
            Some(PolicyRect::new(
                0,
                reserved_top + 24,
                800,
                480 - reserved_top - 24
            ))
        );

        let new_height = 39;
        let resized = handle_event(
            &mut policy,
            PolicyEvent::ShellStatusBarHeightChanged { height: new_height },
        );
        assert_eq!(policy.status_bar_height(), new_height);
        let expected_app_rect = PolicyRect::new(
            0,
            reserved_top + new_height,
            800,
            480 - reserved_top - new_height,
        );
        assert_eq!(policy.view_rect(app1), Some(expected_app_rect));
        assert!(expected_app_rect.y >= reserved_top + new_height);
        assert!(resized.contains(&PolicyDecision::Place {
            view: app1,
            output: PolicyOutputId(0),
            layer: PolicyLayer::Application,
            rect: expected_app_rect,
        }));
    }

    #[test]
    fn shell_overlay_to_shell_bar_falls_back_when_opener_session_closed() {
        let mut policy = FullscreenPolicy::new(800, 480);
        let (s1, s2, s_shell) = (PolicySessionId(1), PolicySessionId(2), PolicySessionId(9));
        let (bar, app1, app2, ov1) = (
            PolicyViewId(90),
            PolicyViewId(10),
            PolicyViewId(20),
            PolicyViewId(30),
        );
        handle_event(
            &mut policy,
            PolicyEvent::ViewCreated {
                session: s_shell,
                view: bar,
                role: PolicyRole::Shell,
            },
        );
        handle_event(
            &mut policy,
            PolicyEvent::ViewCreated {
                session: s1,
                view: app1,
                role: PolicyRole::Application,
            },
        );
        handle_event(
            &mut policy,
            PolicyEvent::ViewCreated {
                session: s2,
                view: app2,
                role: PolicyRole::Application,
            },
        );
        handle_event(&mut policy, PolicyEvent::ShellActivateView { view: app1 });
        handle_event(
            &mut policy,
            PolicyEvent::ShellOverlayCreated {
                session: s_shell,
                view: ov1,
                rect: Some(PolicyRect::new(100, 60, 400, 240)),
            },
        );
        handle_event(
            &mut policy,
            PolicyEvent::FocusTransferred { view: Some(ov1) },
        );
        assert_eq!(policy.focused_view(), Some(ov1));
        assert_eq!(policy.foreground_session(), Some(s1));

        // Closing the opener's session while the overlay holds focus clears the saved opener
        // and advances foreground to s2; transferring focus to the shell bar must fall back
        // via MRU to app2.
        let close_s1 = handle_event(&mut policy, PolicyEvent::SessionClosed { session: s1 });
        assert_eq!(policy.focused_view(), Some(ov1));
        assert_eq!(policy.foreground_session(), Some(s2));
        assert!(close_s1.contains(&PolicyDecision::SetForeground { session: Some(s2) }));

        let bar_decisions = handle_event(
            &mut policy,
            PolicyEvent::FocusTransferred { view: Some(bar) },
        );
        assert_eq!(policy.focused_view(), Some(app2));
        assert_eq!(policy.foreground_session(), Some(s2));
        assert_eq!(
            bar_decisions,
            vec![
                PolicyDecision::Raise { view: app2 },
                PolicyDecision::SetFocus { view: Some(app2) },
            ]
        );
    }

    #[test]
    fn shell_overlay_restore_raises_task_modal_above_later_modeless_dialog() {
        let mut policy = FullscreenPolicy::new(800, 480);
        let (s1, s2, s_shell) = (PolicySessionId(1), PolicySessionId(2), PolicySessionId(9));
        let (bar, app1, app2, ov1, modal_dlg, modeless_dlg) = (
            PolicyViewId(90),
            PolicyViewId(10),
            PolicyViewId(20),
            PolicyViewId(30),
            PolicyViewId(40),
            PolicyViewId(41),
        );
        handle_event(
            &mut policy,
            PolicyEvent::ViewCreated {
                session: s_shell,
                view: bar,
                role: PolicyRole::Shell,
            },
        );
        handle_event(
            &mut policy,
            PolicyEvent::ViewCreated {
                session: s1,
                view: app1,
                role: PolicyRole::Application,
            },
        );
        handle_event(
            &mut policy,
            PolicyEvent::ViewCreated {
                session: s2,
                view: app2,
                role: PolicyRole::Application,
            },
        );
        handle_event(&mut policy, PolicyEvent::ShellActivateView { view: app1 });
        handle_event(
            &mut policy,
            PolicyEvent::ShellOverlayCreated {
                session: s_shell,
                view: ov1,
                rect: Some(PolicyRect::new(100, 60, 400, 240)),
            },
        );
        handle_event(
            &mut policy,
            PolicyEvent::FocusTransferred { view: Some(ov1) },
        );

        handle_event(
            &mut policy,
            PolicyEvent::DialogCreated {
                session: s1,
                view: modal_dlg,
                parent: Some(app1),
                modality: DialogModality::TaskModal,
                requested_size: Some((200, 100)),
            },
        );
        handle_event(
            &mut policy,
            PolicyEvent::DialogCreated {
                session: s1,
                view: modeless_dlg,
                parent: Some(app1),
                modality: DialogModality::Modeless,
                requested_size: Some((200, 100)),
            },
        );

        let restore = handle_event(
            &mut policy,
            PolicyEvent::ViewDestroyed {
                session: s_shell,
                view: ov1,
            },
        );
        assert_eq!(policy.focused_view(), Some(modal_dlg));
        let last_raise = restore.iter().rev().find_map(|d| match *d {
            PolicyDecision::Raise { view } => Some(view),
            _ => None,
        });
        assert_eq!(
            last_raise,
            Some(modal_dlg),
            "focused task-modal dialog must be raised last above later modeless dialog: {restore:?}"
        );
    }

    #[test]
    fn shell_overlay_background_standalone_dialog_defers_focus_until_overlay_exit() {
        for modality in [DialogModality::TaskModal, DialogModality::Modeless] {
            let mut policy = FullscreenPolicy::new(800, 480);
            let (s1, s2, s_shell) = (PolicySessionId(1), PolicySessionId(2), PolicySessionId(9));
            let (app1, app2, ov1, standalone_dlg) = (
                PolicyViewId(10),
                PolicyViewId(20),
                PolicyViewId(30),
                PolicyViewId(43),
            );
            handle_event(
                &mut policy,
                PolicyEvent::ViewCreated {
                    session: s1,
                    view: app1,
                    role: PolicyRole::Application,
                },
            );
            handle_event(
                &mut policy,
                PolicyEvent::ViewCreated {
                    session: s2,
                    view: app2,
                    role: PolicyRole::Application,
                },
            );
            handle_event(&mut policy, PolicyEvent::ShellActivateView { view: app1 });
            handle_event(
                &mut policy,
                PolicyEvent::ShellOverlayCreated {
                    session: s_shell,
                    view: ov1,
                    rect: Some(PolicyRect::new(100, 60, 400, 240)),
                },
            );
            handle_event(
                &mut policy,
                PolicyEvent::FocusTransferred { view: Some(ov1) },
            );

            // Creating a parentless standalone dialog while ov1 holds focus keeps ov1 focused
            // and raised, deferring focus to the standalone dialog until ov1 closes.
            let create = handle_event(
                &mut policy,
                PolicyEvent::DialogCreated {
                    session: s2,
                    view: standalone_dlg,
                    parent: None,
                    modality,
                    requested_size: Some((240, 140)),
                },
            );
            assert_eq!(policy.focused_view(), Some(ov1));
            assert_eq!(policy.foreground_session(), Some(s1));
            assert!(!create.iter().any(|d| matches!(
                d,
                PolicyDecision::SetFocus { .. } | PolicyDecision::SetForeground { .. }
            )));
            assert_eq!(create.last(), Some(&PolicyDecision::Raise { view: ov1 }));

            let restore = handle_event(
                &mut policy,
                PolicyEvent::ViewDestroyed {
                    session: s_shell,
                    view: ov1,
                },
            );
            assert_eq!(policy.focused_view(), Some(standalone_dlg));
            assert_eq!(policy.foreground_session(), Some(s2));
            assert_eq!(
                restore,
                vec![
                    PolicyDecision::Raise {
                        view: standalone_dlg,
                    },
                    PolicyDecision::SetFocus {
                        view: Some(standalone_dlg),
                    },
                    PolicyDecision::SetForeground { session: Some(s2) },
                ]
            );
        }
    }

    #[test]
    fn shell_bar_focus_loss_reasserts_active_app_and_updates_foreground() {
        let mut policy = FullscreenPolicy::new(800, 480);
        let (s1, s2, s_shell) = (PolicySessionId(1), PolicySessionId(2), PolicySessionId(9));
        let (bar, app1, app2, app3, ov1) = (
            PolicyViewId(90),
            PolicyViewId(10),
            PolicyViewId(20),
            PolicyViewId(21),
            PolicyViewId(30),
        );
        handle_event(
            &mut policy,
            PolicyEvent::ViewCreated {
                session: s_shell,
                view: bar,
                role: PolicyRole::Shell,
            },
        );
        handle_event(
            &mut policy,
            PolicyEvent::ViewCreated {
                session: s1,
                view: app1,
                role: PolicyRole::Application,
            },
        );
        handle_event(
            &mut policy,
            PolicyEvent::ViewCreated {
                session: s2,
                view: app2,
                role: PolicyRole::Application,
            },
        );
        handle_event(&mut policy, PolicyEvent::ShellActivateView { view: app1 });
        handle_event(
            &mut policy,
            PolicyEvent::ShellOverlayCreated {
                session: s_shell,
                view: ov1,
                rect: Some(PolicyRect::new(100, 60, 400, 240)),
            },
        );
        handle_event(
            &mut policy,
            PolicyEvent::FocusTransferred { view: Some(ov1) },
        );

        // Background app view from s2 becomes the deferred restore target.
        handle_event(
            &mut policy,
            PolicyEvent::ViewCreated {
                session: s2,
                view: app3,
                role: PolicyRole::Application,
            },
        );
        // Transferring from overlay to bar restores app3 and updates policy foreground to s2.
        let to_bar = handle_event(
            &mut policy,
            PolicyEvent::FocusTransferred { view: Some(bar) },
        );
        assert_eq!(policy.focused_view(), Some(app3));
        assert_eq!(policy.foreground_session(), Some(s2));
        assert!(to_bar.contains(&PolicyDecision::SetForeground { session: Some(s2) }));

        // Losing focus on the bar (hide path) re-asserts app3 via SetFocus + Raise.
        let bar_lost = handle_event(&mut policy, PolicyEvent::FocusHolderLost { previous: bar });
        assert_eq!(
            bar_lost,
            vec![
                PolicyDecision::Raise { view: app3 },
                PolicyDecision::SetFocus { view: Some(app3) },
            ]
        );

        // Destroying the focused bar (ViewDestroyed followed by FocusHolderLost) also re-asserts.
        let destroy_bar = handle_event(
            &mut policy,
            PolicyEvent::ViewDestroyed {
                session: s_shell,
                view: bar,
            },
        );
        assert!(
            !destroy_bar
                .iter()
                .any(|d| matches!(d, PolicyDecision::SetFocus { .. })),
            "unfocused bar destruction must not emit SetFocus on its own"
        );
        let lost_after_destroy =
            handle_event(&mut policy, PolicyEvent::FocusHolderLost { previous: bar });
        assert_eq!(
            lost_after_destroy,
            vec![
                PolicyDecision::Raise { view: app3 },
                PolicyDecision::SetFocus { view: Some(app3) },
            ]
        );
    }

    #[test]
    fn adding_secondary_output_leaves_primary_views_and_focus_unchanged() {
        let mut policy = FullscreenPolicy::new(480, 200).with_trusted_reserved_height(24);
        let (s1, app_a) = (PolicySessionId(1), PolicyViewId(1));
        handle_event(
            &mut policy,
            PolicyEvent::ViewCreated {
                session: s1,
                view: app_a,
                role: PolicyRole::Application,
            },
        );
        let rect_before = policy.view_rect(app_a);
        let decisions = handle_event(
            &mut policy,
            PolicyEvent::OutputConfigured {
                output: PolicyOutputId(1),
                width: 640,
                height: 480,
            },
        );
        assert!(decisions.is_empty());
        assert_eq!(policy.focused_view(), Some(app_a));
        assert_eq!(policy.foreground_session(), Some(s1));
        assert_eq!(policy.view_rect(app_a), rect_before);
        assert_eq!(
            policy.live_outputs(),
            vec![PolicyOutputId(0), PolicyOutputId(1)]
        );
        assert_eq!(
            policy.output_dimensions(PolicyOutputId(1)),
            Some((640, 480))
        );
    }

    #[test]
    fn removing_secondary_output_migrates_shell_and_focused_or_background_apps() {
        let mut policy = FullscreenPolicy::new(320, 200).with_trusted_reserved_height(24);
        let (s_shell, s1, s2) = (PolicySessionId(1), PolicySessionId(2), PolicySessionId(3));
        let (bar_sec, app_a, app_b) = (PolicyViewId(1), PolicyViewId(2), PolicyViewId(3));

        handle_event(
            &mut policy,
            PolicyEvent::OutputConfigured {
                output: PolicyOutputId(1),
                width: 800,
                height: 480,
            },
        );
        handle_event(
            &mut policy,
            PolicyEvent::ViewCreated {
                session: s1,
                view: app_a,
                role: PolicyRole::Application,
            },
        );
        handle_event(
            &mut policy,
            PolicyEvent::ViewCreated {
                session: s_shell,
                view: bar_sec,
                role: PolicyRole::Shell,
            },
        );
        handle_event(
            &mut policy,
            PolicyEvent::ViewOutputChanged {
                view: bar_sec,
                output: PolicyOutputId(1),
            },
        );
        handle_event(
            &mut policy,
            PolicyEvent::ViewCreated {
                session: s2,
                view: app_b,
                role: PolicyRole::Application,
            },
        );
        handle_event(
            &mut policy,
            PolicyEvent::ViewOutputChanged {
                view: app_b,
                output: PolicyOutputId(1),
            },
        );
        assert_eq!(policy.focused_view(), Some(app_b));
        assert_eq!(policy.foreground_session(), Some(s2));
        assert_eq!(policy.view_output(app_b), Some(PolicyOutputId(1)));

        // Remove larger output 1 hosting focused app_b + bar_sec -> migrate onto smaller output 0.
        let decisions = handle_event(
            &mut policy,
            PolicyEvent::OutputRemoved {
                output: PolicyOutputId(1),
            },
        );
        assert_eq!(policy.live_outputs(), vec![PolicyOutputId(0)]);
        assert_eq!(policy.view_output(bar_sec), Some(PolicyOutputId(0)));
        assert_eq!(policy.view_output(app_b), Some(PolicyOutputId(0)));
        assert_eq!(policy.focused_view(), Some(app_b));
        assert_eq!(policy.foreground_session(), Some(s2));
        // Every migrated placement lies strictly below output 0's reserved strip (y >= 24, bottom <= 200).
        for dec in &decisions {
            if let PolicyDecision::Place { output, rect, .. } = *dec {
                assert_eq!(output, PolicyOutputId(0));
                assert!(rect.y >= 24, "rect {rect:?} overlaps reserved strip");
                assert!(rect.x + rect.width <= 320);
                assert!(rect.y + rect.height <= 200);
            }
        }
        assert!(decisions.contains(&PolicyDecision::Raise { view: app_b }));

        // Background app migration preserves focus on primary app_a without focus steal.
        handle_event(
            &mut policy,
            PolicyEvent::OutputConfigured {
                output: PolicyOutputId(2),
                width: 640,
                height: 480,
            },
        );
        handle_event(
            &mut policy,
            PolicyEvent::ViewOutputChanged {
                view: app_b,
                output: PolicyOutputId(2),
            },
        );
        handle_event(&mut policy, PolicyEvent::ShellActivateView { view: app_a });
        assert_eq!(policy.focused_view(), Some(app_a));

        let bg_mig = handle_event(
            &mut policy,
            PolicyEvent::OutputRemoved {
                output: PolicyOutputId(2),
            },
        );
        assert_eq!(policy.focused_view(), Some(app_a));
        assert_eq!(policy.foreground_session(), Some(s1));
        assert!(
            !bg_mig
                .iter()
                .any(|d| matches!(d, PolicyDecision::SetFocus { .. })),
            "background migration must not emit SetFocus"
        );
        assert!(bg_mig.contains(&PolicyDecision::Raise { view: app_a }));
    }

    #[test]
    fn removing_output_migrates_modal_dialog_dismisses_popup_and_preserves_overlay_restore() {
        let mut policy = FullscreenPolicy::new(320, 200).with_trusted_reserved_height(24);
        let (s_shell, s1, s2) = (PolicySessionId(1), PolicySessionId(2), PolicySessionId(3));
        let (app_a, app_b, dlg, pop, ov) = (
            PolicyViewId(1),
            PolicyViewId(2),
            PolicyViewId(3),
            PolicyViewId(4),
            PolicyViewId(5),
        );

        handle_event(
            &mut policy,
            PolicyEvent::OutputConfigured {
                output: PolicyOutputId(1),
                width: 640,
                height: 480,
            },
        );
        handle_event(
            &mut policy,
            PolicyEvent::ViewCreated {
                session: s1,
                view: app_a,
                role: PolicyRole::Application,
            },
        );
        handle_event(
            &mut policy,
            PolicyEvent::ViewCreated {
                session: s2,
                view: app_b,
                role: PolicyRole::Application,
            },
        );
        handle_event(
            &mut policy,
            PolicyEvent::ViewOutputChanged {
                view: app_b,
                output: PolicyOutputId(1),
            },
        );
        handle_event(
            &mut policy,
            PolicyEvent::DialogCreated {
                session: s2,
                view: dlg,
                parent: Some(app_b),
                modality: DialogModality::TaskModal,
                requested_size: Some((200, 120)),
            },
        );
        assert_eq!(policy.view_output(dlg), Some(PolicyOutputId(1)));
        assert_eq!(policy.focused_view(), Some(dlg));

        // Popup anchored to task-modal dialog on output 1.
        handle_event(
            &mut policy,
            PolicyEvent::PopupCreated {
                session: s2,
                view: pop,
                parent: dlg,
                anchor: PopupAnchor {
                    anchor: PolicyRect::new(10, 10, 20, 16),
                    width: 80,
                    height: 60,
                },
            },
        );
        assert_eq!(policy.focused_view(), Some(pop));

        // Remove output 1 -> popup dismissed, focus restores to surviving task-modal dialog on output 0,
        // parent app_b + dialog dlg migrate together clamped below reserved strip.
        let removed_1 = handle_event(
            &mut policy,
            PolicyEvent::OutputRemoved {
                output: PolicyOutputId(1),
            },
        );
        assert!(removed_1.contains(&PolicyDecision::Dismiss { view: pop }));
        assert_eq!(policy.focused_view(), Some(dlg));
        assert_eq!(policy.view_output(app_b), Some(PolicyOutputId(0)));
        assert_eq!(policy.view_output(dlg), Some(PolicyOutputId(0)));
        assert!(removed_1.contains(&PolicyDecision::SetFocus { view: Some(dlg) }));

        // ShellOverlay on secondary output 2 opened over app_a migrates and still restores app_a on close.
        handle_event(
            &mut policy,
            PolicyEvent::OutputConfigured {
                output: PolicyOutputId(2),
                width: 800,
                height: 480,
            },
        );
        handle_event(&mut policy, PolicyEvent::ShellActivateView { view: app_a });
        handle_event(
            &mut policy,
            PolicyEvent::ShellOverlayCreated {
                session: s_shell,
                view: ov,
                rect: Some(PolicyRect::new(500, 10, 260, 160)),
            },
        );
        handle_event(
            &mut policy,
            PolicyEvent::ViewOutputChanged {
                view: ov,
                output: PolicyOutputId(2),
            },
        );
        handle_event(
            &mut policy,
            PolicyEvent::FocusTransferred { view: Some(ov) },
        );
        assert_eq!(policy.focused_view(), Some(ov));

        let removed_2 = handle_event(
            &mut policy,
            PolicyEvent::OutputRemoved {
                output: PolicyOutputId(2),
            },
        );
        assert_eq!(policy.view_output(ov), Some(PolicyOutputId(0)));
        assert_eq!(policy.focused_view(), Some(ov));
        let ov_rect = policy.view_rect(ov).expect("clamped overlay rect");
        assert!(
            ov_rect.y >= 24
                && ov_rect.x + ov_rect.width <= 320
                && ov_rect.y + ov_rect.height <= 200
        );
        assert!(removed_2.contains(&PolicyDecision::Raise { view: ov }));

        // Closing the migrated ShellOverlay restores opener app_a.
        let closed_ov = handle_event(
            &mut policy,
            PolicyEvent::ViewDestroyed {
                session: s_shell,
                view: ov,
            },
        );
        assert_eq!(policy.focused_view(), Some(app_a));
        assert!(closed_ov.contains(&PolicyDecision::SetFocus { view: Some(app_a) }));

        // Removing the sole remaining output is a no-op.
        let sole = handle_event(
            &mut policy,
            PolicyEvent::OutputRemoved {
                output: PolicyOutputId(0),
            },
        );
        assert!(sole.is_empty());
        assert_eq!(policy.live_outputs(), vec![PolicyOutputId(0)]);
    }

    #[test]
    fn primary_output_removal_promotes_lowest_surviving_migrates_views_and_dismisses_popup() {
        let mut policy = FullscreenPolicy::new(320, 200).with_trusted_reserved_height(24);
        let s_app = PolicySessionId(1);
        let s_shell = PolicySessionId(2);
        let app_a = PolicyViewId(10);
        let pop_p = PolicyViewId(11);
        let bar = PolicyViewId(12);
        let dlg_d = PolicyViewId(13);

        // Configure larger secondary output 1 (640x480).
        handle_event(
            &mut policy,
            PolicyEvent::OutputConfigured {
                output: PolicyOutputId(1),
                width: 640,
                height: 480,
            },
        );
        // Place status bar, app A, and focused popup P on primary output 0.
        handle_event(
            &mut policy,
            PolicyEvent::ViewCreated {
                session: s_shell,
                view: bar,
                role: PolicyRole::Shell,
            },
        );
        handle_event(
            &mut policy,
            PolicyEvent::ViewCreated {
                session: s_app,
                view: app_a,
                role: PolicyRole::Application,
            },
        );
        handle_event(
            &mut policy,
            PolicyEvent::PopupCreated {
                session: s_app,
                view: pop_p,
                parent: app_a,
                anchor: PopupAnchor {
                    anchor: PolicyRect::new(10, 10, 20, 16),
                    width: 80,
                    height: 60,
                },
            },
        );
        assert_eq!(policy.focused_view(), Some(pop_p));
        assert_eq!(policy.view_output(app_a), Some(PolicyOutputId(0)));

        // Removing primary output 0 must promote output 1, dismiss P, restore focus to A,
        // and place both bar and A at output 1's dimensions (640x480, trusted_bar=24, bar=24).
        let rem0 = handle_event(
            &mut policy,
            PolicyEvent::OutputRemoved {
                output: PolicyOutputId(0),
            },
        );
        assert!(rem0.contains(&PolicyDecision::Dismiss { view: pop_p }));
        assert!(rem0.contains(&PolicyDecision::SetFocus { view: Some(app_a) }));
        assert_eq!(policy.focused_view(), Some(app_a));
        assert_eq!(policy.live_outputs(), vec![PolicyOutputId(1)]);
        assert_eq!(policy.view_output(app_a), Some(PolicyOutputId(1)));
        assert_eq!(policy.view_output(bar), Some(PolicyOutputId(1)));
        let expected_app_rect = PolicyRect::new(0, 48, 640, 432);
        assert_eq!(policy.view_rect(app_a), Some(expected_app_rect));
        assert!(rem0.contains(&PolicyDecision::Place {
            view: app_a,
            output: PolicyOutputId(1),
            layer: PolicyLayer::Application,
            rect: expected_app_rect,
        }));

        // ViewOutputChanged: moving an application moves its child dialog & popup together,
        // while standalone ViewOutputChanged on a parented dialog is ignored.
        handle_event(
            &mut policy,
            PolicyEvent::OutputConfigured {
                output: PolicyOutputId(2),
                width: 800,
                height: 600,
            },
        );
        handle_event(
            &mut policy,
            PolicyEvent::DialogCreated {
                session: s_app,
                view: dlg_d,
                parent: Some(app_a),
                modality: DialogModality::TaskModal,
                requested_size: Some((200, 120)),
            },
        );
        let pop2 = PolicyViewId(14);
        let pop3 = PolicyViewId(15);
        handle_event(
            &mut policy,
            PolicyEvent::PopupCreated {
                session: s_app,
                view: pop2,
                parent: dlg_d,
                anchor: PopupAnchor {
                    anchor: PolicyRect::new(8, 8, 16, 16),
                    width: 60,
                    height: 40,
                },
            },
        );
        handle_event(
            &mut policy,
            PolicyEvent::PopupCreated {
                session: s_app,
                view: pop3,
                parent: pop2,
                anchor: PopupAnchor {
                    anchor: PolicyRect::new(4, 4, 10, 10),
                    width: 40,
                    height: 24,
                },
            },
        );
        // Standalone move of parented dialog dlg_d must be ignored.
        let ignored = handle_event(
            &mut policy,
            PolicyEvent::ViewOutputChanged {
                view: dlg_d,
                output: PolicyOutputId(2),
            },
        );
        assert!(ignored.is_empty());
        assert_eq!(policy.view_output(dlg_d), Some(PolicyOutputId(1)));
        // Moving root app_a moves app_a, child dlg_d, 1st-level pop2, and 2nd-level nested pop3 together.
        let moved = handle_event(
            &mut policy,
            PolicyEvent::ViewOutputChanged {
                view: app_a,
                output: PolicyOutputId(2),
            },
        );
        assert!(!moved.is_empty());
        assert_eq!(policy.view_output(app_a), Some(PolicyOutputId(2)));
        assert_eq!(policy.view_output(dlg_d), Some(PolicyOutputId(2)));
        assert_eq!(policy.view_output(pop2), Some(PolicyOutputId(2)));
        assert_eq!(policy.view_output(pop3), Some(PolicyOutputId(2)));

        // Removing a secondary output while primary is 0x0 must still clear stale output IDs.
        let mut zero_primary = FullscreenPolicy::new(0, 0);
        handle_event(
            &mut zero_primary,
            PolicyEvent::OutputConfigured {
                output: PolicyOutputId(1),
                width: 320,
                height: 200,
            },
        );
        handle_event(
            &mut zero_primary,
            PolicyEvent::ViewCreated {
                session: s_app,
                view: app_a,
                role: PolicyRole::Application,
            },
        );
        handle_event(
            &mut zero_primary,
            PolicyEvent::ViewOutputChanged {
                view: app_a,
                output: PolicyOutputId(1),
            },
        );
        assert_eq!(zero_primary.view_output(app_a), Some(PolicyOutputId(1)));
        let _ = handle_event(
            &mut zero_primary,
            PolicyEvent::OutputRemoved {
                output: PolicyOutputId(1),
            },
        );
        assert_eq!(zero_primary.view_output(app_a), Some(PolicyOutputId(0)));
    }
}
