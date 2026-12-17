//! Framework-side multi-surface lifecycle, pure-integer positioning and output
//! bounds clamping, parent-chain cascade closure, and stacking-order queries
//! for `Main`, `Popup`, `Dialog`, and `Overlay` surfaces.
//!
//! Stacking order is queried strictly within `kosmo-ui` without adding any
//! method or variant to `kosmo-platform`. All data structures use ordered
//! deterministic containers (`BTreeMap`, `BTreeSet`, `Vec`) and integer
//! arithmetic with zero floating-point math and zero `unsafe`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use kosmo_platform::{
    PixelSize, PlatformError, SurfaceId, SurfacePort, SurfaceRequest, SurfaceRole,
};
use kosmo_types::{DamageRect, PixelFormat};

use crate::app::App;
use crate::round::Runtime;

/// Reason a multi-surface operation was rejected by [`SurfaceManager`].
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurfaceError {
    /// Named parent surface does not exist in the manager.
    InvalidParent,
    /// Refused to attach an application `Dialog` beneath an `Overlay` surface
    /// or any descendant of an `Overlay`.
    DialogUnderOverlay,
    /// Named surface does not exist in the manager.
    SurfaceNotFound,
    /// Operation is invalid for the surface's role (for example repositioning a
    /// non-overlay surface via `reposition_overlay`).
    WrongRole,
    /// Caller lacks shell privilege to obtain a system-dialog capability (for
    /// example requesting one from a `Main`, `Popup`, `Dialog`, or untracked
    /// `Overlay` surface).
    PrivilegeRequired,
    /// Underlying platform surface port returned an error.
    Platform(PlatformError),
}

impl From<PlatformError> for SurfaceError {
    fn from(error: PlatformError) -> SurfaceError {
        SurfaceError::Platform(error)
    }
}

impl fmt::Display for SurfaceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SurfaceError::InvalidParent => f.write_str("invalid-parent"),
            SurfaceError::DialogUnderOverlay => f.write_str("dialog-under-overlay"),
            SurfaceError::SurfaceNotFound => f.write_str("surface-not-found"),
            SurfaceError::WrongRole => f.write_str("wrong-role"),
            SurfaceError::PrivilegeRequired => f.write_str("privilege-required"),
            SurfaceError::Platform(err) => write!(f, "platform-error:{err}"),
        }
    }
}

impl std::error::Error for SurfaceError {}

/// Non-`Copy`, non-`Clone` capability binding a system modal dialog to one
/// live [`SurfaceRole::Overlay`] surface grant opened through
/// [`SurfaceManager::open_overlay`].
///
/// Trust boundary note: because `SurfacePort` is a public `kosmo-platform`
/// trait, the real OS/IPC privilege boundary is enforced by the display server
/// (which rejects unprivileged `Overlay` / `ShellManager` requests with
/// `PermissionDenied`). Within `kosmo-ui` and `kosmo-controls`,
/// `SystemDialogCap` prevents non-overlay API misuse, binds the system dialog
/// to a single overlay surface, and invalidates stale capabilities once the
/// backing overlay is closed, destroyed, lost, or cleared.
#[derive(Debug, PartialEq, Eq)]
pub struct SystemDialogCap {
    surface: SurfaceId,
    grant_id: u64,
}

impl SystemDialogCap {
    /// The live privileged overlay surface that backed this capability.
    pub const fn surface(&self) -> SurfaceId {
        self.surface
    }
}

/// Metadata tracked by [`SurfaceManager`] for one live framework surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ManagedSurface {
    /// Platform surface identity.
    pub id: SurfaceId,
    /// Surface role (`Main`, `Popup`, `Dialog`, or `Overlay`).
    pub role: SurfaceRole,
    /// Positioned and output-clamped bounds in output pixel coordinates.
    pub bounds: DamageRect,
    /// Requested logical size of the surface before output clamping, preserved
    /// so [`SurfaceManager::set_output`] restores up to the requested size when
    /// the output grows again.
    pub requested_size: PixelSize,
    /// Parent surface identity, if any.
    pub parent: Option<SurfaceId>,
    /// Whether this surface is a modal dialog trapping input.
    pub modal: bool,
    /// Monotonic stacking sequence assigned on creation.
    pub stack_rank: u64,
}

/// Computes deterministic output-clamped bounds for a `Popup` anchored at
/// `anchor` (in `parent_bounds` coordinates).
///
/// Places the popup below the anchor when it fits within `output`, flips above
/// the anchor when overflowing the bottom edge and room exists above, and
/// clamps `(x, y, width, height)` strictly inside `(0, 0, output.width,
/// output.height)`.
pub fn position_popup(
    parent_bounds: DamageRect,
    anchor: DamageRect,
    size: PixelSize,
    output: PixelSize,
) -> DamageRect {
    let out_w = output.width();
    let out_h = output.height();
    let w = size.width().min(out_w).max(1);
    let h = size.height().min(out_h).max(1);

    let anchor_x = parent_bounds.x().saturating_add(anchor.x());
    let anchor_y = parent_bounds.y().saturating_add(anchor.y());
    let below_y = anchor_y.saturating_add(anchor.height());

    let y = if below_y.saturating_add(h) <= out_h {
        below_y
    } else if anchor_y >= h {
        anchor_y - h
    } else {
        out_h.saturating_sub(h)
    };
    let x = anchor_x.min(out_w.saturating_sub(w));
    clamped_rect(x, y, w, h, output)
}

/// Computes deterministic output-clamped bounds for a `Dialog` centered over
/// `parent_bounds` (or `output` when unparented).
pub fn position_dialog(
    parent_bounds: Option<DamageRect>,
    size: PixelSize,
    output: PixelSize,
) -> DamageRect {
    let out_w = output.width();
    let out_h = output.height();
    let w = size.width().min(out_w).max(1);
    let h = size.height().min(out_h).max(1);

    let (ref_x, ref_y, ref_w, ref_h) = match parent_bounds {
        Some(pb) => (pb.x(), pb.y(), pb.width(), pb.height()),
        None => (0, 0, out_w, out_h),
    };
    let x = ref_x
        .saturating_add(ref_w.saturating_sub(w) / 2)
        .min(out_w.saturating_sub(w));
    let y = ref_y
        .saturating_add(ref_h.saturating_sub(h) / 2)
        .min(out_h.saturating_sub(h));
    clamped_rect(x, y, w, h, output)
}

/// Computes deterministic output-clamped bounds for an `Overlay` at
/// `(origin_x, origin_y)`.
pub fn position_overlay(
    origin_x: u32,
    origin_y: u32,
    size: PixelSize,
    output: PixelSize,
) -> DamageRect {
    let out_w = output.width();
    let out_h = output.height();
    let w = size.width().min(out_w).max(1);
    let h = size.height().min(out_h).max(1);
    let x = origin_x.min(out_w.saturating_sub(w));
    let y = origin_y.min(out_h.saturating_sub(h));
    clamped_rect(x, y, w, h, output)
}

const MIN_PIXEL_SIZE: PixelSize = match PixelSize::new(1, 1) {
    Some(size) => size,
    None => panic!("1x1 pixel size is non-zero"),
};

const MIN_DAMAGE_RECT: DamageRect = match DamageRect::new(0, 0, 1, 1) {
    Some(rect) => rect,
    None => panic!("1x1 damage rect is non-zero"),
};

fn clamped_rect(x: u32, y: u32, w: u32, h: u32, output: PixelSize) -> DamageRect {
    let cw = w.min(output.width()).max(1);
    let ch = h.min(output.height()).max(1);
    let cx = x.min(output.width().saturating_sub(cw));
    let cy = y.min(output.height().saturating_sub(ch));
    // `cw >= 1` and `ch >= 1` so `DamageRect::new` cannot return `None`.
    match DamageRect::new(cx, cy, cw, ch) {
        Some(rect) => rect,
        None => MIN_DAMAGE_RECT,
    }
}

fn rect_of_size(size: PixelSize) -> DamageRect {
    match DamageRect::new(0, 0, size.width(), size.height()) {
        Some(rect) => rect,
        None => MIN_DAMAGE_RECT,
    }
}

/// Framework multi-surface coordinator for `Main`, `Popup`, `Dialog`, and
/// `Overlay` surfaces.
///
/// Tracks surface bounds clamped to the output, enforces that application
/// dialogs never parent under or stack above system overlays, cascades parent
/// closure to descendant surfaces, and exposes stacking-order queries strictly
/// inside `kosmo-ui`.
#[derive(Clone, Debug)]
pub struct SurfaceManager {
    output: PixelSize,
    surfaces: BTreeMap<SurfaceId, ManagedSurface>,
    verified_overlays: BTreeMap<SurfaceId, u64>,
    next_rank: u64,
    next_grant_id: u64,
}

impl SurfaceManager {
    /// Constructs an empty manager bounded by `output`.
    pub fn new(output: PixelSize) -> SurfaceManager {
        SurfaceManager {
            output,
            surfaces: BTreeMap::new(),
            verified_overlays: BTreeMap::new(),
            next_rank: 1,
            next_grant_id: 1,
        }
    }

    /// Returns the configured output size used for positioning and clamping.
    pub const fn output(&self) -> PixelSize {
        self.output
    }

    /// Updates the output size and deterministically re-clamps all live
    /// surface bounds from their preserved `requested_size` inside the new
    /// output.
    pub fn set_output(&mut self, output: PixelSize) {
        self.output = output;
        let ordered: Vec<SurfaceId> = self.stacking_order();
        for id in ordered {
            let Some(&entry) = self.surfaces.get(&id) else {
                continue;
            };
            let new_size = PixelSize::new(
                entry.requested_size.width().min(output.width()).max(1),
                entry.requested_size.height().min(output.height()).max(1),
            )
            .unwrap_or(MIN_PIXEL_SIZE);
            let new_bounds = match entry.role {
                SurfaceRole::Main => {
                    clamped_rect(0, 0, new_size.width(), new_size.height(), output)
                }
                SurfaceRole::Popup { parent, anchor } => {
                    let parent_bounds = self
                        .surfaces
                        .get(&parent)
                        .map_or(rect_of_size(output), |p| p.bounds);
                    position_popup(parent_bounds, anchor, new_size, output)
                }
                SurfaceRole::Dialog { parent, .. } => {
                    let parent_bounds =
                        parent.and_then(|p| self.surfaces.get(&p)).map(|s| s.bounds);
                    position_dialog(parent_bounds, new_size, output)
                }
                SurfaceRole::Overlay => {
                    position_overlay(entry.bounds.x(), entry.bounds.y(), new_size, output)
                }
                _ => clamped_rect(
                    entry.bounds.x(),
                    entry.bounds.y(),
                    new_size.width(),
                    new_size.height(),
                    output,
                ),
            };
            if let Some(slot) = self.surfaces.get_mut(&id) {
                slot.bounds = new_bounds;
            }
        }
    }

    /// Returns `true` when `id` is currently tracked as live.
    pub fn contains(&self, id: SurfaceId) -> bool {
        self.surfaces.contains_key(&id)
    }

    /// Returns the number of tracked live surfaces.
    pub fn len(&self) -> usize {
        self.surfaces.len()
    }

    /// Returns `true` when no surfaces are tracked.
    pub fn is_empty(&self) -> bool {
        self.surfaces.is_empty()
    }

    /// Looks up metadata for `id`.
    pub fn surface(&self, id: SurfaceId) -> Option<&ManagedSurface> {
        self.surfaces.get(&id)
    }

    /// Returns the positioned and output-clamped bounds of `id`.
    pub fn bounds(&self, id: SurfaceId) -> Option<DamageRect> {
        self.surfaces.get(&id).map(|s| s.bounds)
    }

    /// Returns the parent surface of `id`, if any.
    pub fn parent_of(&self, id: SurfaceId) -> Option<SurfaceId> {
        self.surfaces.get(&id).and_then(|s| s.parent)
    }

    /// Returns the topmost live modal dialog surface, if any.
    pub fn topmost_modal(&self) -> Option<SurfaceId> {
        self.surfaces
            .values()
            .filter(|s| s.modal)
            .max_by_key(|s| (s.stack_rank, s.id))
            .map(|s| s.id)
    }

    /// Registers a surface already created on the platform (for example via a
    /// script or external host startup), validating role invariants and
    /// computing clamped bounds.
    pub fn track_created(
        &mut self,
        id: SurfaceId,
        request: SurfaceRequest,
        origin: Option<(u32, u32)>,
    ) -> Result<DamageRect, SurfaceError> {
        let (parent, modal, bounds) = match request.role {
            SurfaceRole::Main => (
                None,
                false,
                clamped_rect(
                    0,
                    0,
                    request.size.width(),
                    request.size.height(),
                    self.output,
                ),
            ),
            SurfaceRole::Popup { parent, anchor } => {
                let parent_bounds = self
                    .surfaces
                    .get(&parent)
                    .ok_or(SurfaceError::InvalidParent)?
                    .bounds;
                let rect = position_popup(parent_bounds, anchor, request.size, self.output);
                (Some(parent), false, rect)
            }
            SurfaceRole::Dialog { parent, modal } => {
                if let Some(p) = parent {
                    if !self.surfaces.contains_key(&p) {
                        return Err(SurfaceError::InvalidParent);
                    }
                    if self.has_overlay_ancestor(p) {
                        return Err(SurfaceError::DialogUnderOverlay);
                    }
                }
                let parent_bounds = parent.and_then(|p| self.surfaces.get(&p)).map(|s| s.bounds);
                let rect = position_dialog(parent_bounds, request.size, self.output);
                (parent, modal, rect)
            }
            SurfaceRole::Overlay => {
                let (ox, oy) = origin.unwrap_or((0, 0));
                let rect = position_overlay(ox, oy, request.size, self.output);
                (None, false, rect)
            }
            _ => {
                let (ox, oy) = origin.unwrap_or((0, 0));
                let rect = clamped_rect(
                    ox,
                    oy,
                    request.size.width(),
                    request.size.height(),
                    self.output,
                );
                (None, false, rect)
            }
        };

        let rank = self.next_rank;
        self.next_rank = self.next_rank.saturating_add(1);
        self.verified_overlays.remove(&id);
        self.surfaces.insert(
            id,
            ManagedSurface {
                id,
                role: request.role,
                bounds,
                requested_size: request.size,
                parent,
                modal,
                stack_rank: rank,
            },
        );
        Ok(bounds)
    }

    /// Creates and registers an anchored `Popup` surface on `platform`,
    /// registering its parent link on `runtime`.
    #[allow(
        clippy::too_many_arguments,
        reason = "mirrors SurfaceRequest fields alongside platform and runtime handles"
    )]
    pub fn open_popup<A: App, P: SurfacePort>(
        &mut self,
        platform: &mut P,
        runtime: &mut Runtime<A>,
        parent: SurfaceId,
        anchor: DamageRect,
        size: PixelSize,
        format: PixelFormat,
    ) -> Result<SurfaceId, SurfaceError> {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-ui::surface_open");
        if !self.surfaces.contains_key(&parent) {
            return Err(SurfaceError::InvalidParent);
        }
        let request = SurfaceRequest {
            role: SurfaceRole::Popup { parent, anchor },
            size,
            format,
        };
        let id = platform.create_surface(request)?;
        self.track_created(id, request, None)?;
        runtime.register_surface_parent(id, parent);
        Ok(id)
    }

    /// Creates and registers a `Dialog` surface on `platform`, refusing any
    /// parent that is an `Overlay` or has an `Overlay` ancestor.
    #[allow(
        clippy::too_many_arguments,
        reason = "mirrors SurfaceRequest fields alongside platform and runtime handles"
    )]
    pub fn open_dialog<A: App, P: SurfacePort>(
        &mut self,
        platform: &mut P,
        runtime: &mut Runtime<A>,
        parent: Option<SurfaceId>,
        modal: bool,
        size: PixelSize,
        format: PixelFormat,
    ) -> Result<SurfaceId, SurfaceError> {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-ui::surface_open");
        if let Some(p) = parent {
            if !self.surfaces.contains_key(&p) {
                return Err(SurfaceError::InvalidParent);
            }
            if self.has_overlay_ancestor(p) {
                return Err(SurfaceError::DialogUnderOverlay);
            }
        }
        let request = SurfaceRequest {
            role: SurfaceRole::Dialog { parent, modal },
            size,
            format,
        };
        let id = platform.create_surface(request)?;
        self.track_created(id, request, None)?;
        if let Some(p) = parent {
            runtime.register_surface_parent(id, p);
        }
        Ok(id)
    }

    /// Creates and registers an `Overlay` surface on `platform`, positioned at
    /// `origin` and clamped to output bounds.
    pub fn open_overlay<P: SurfacePort>(
        &mut self,
        platform: &mut P,
        origin: (u32, u32),
        size: PixelSize,
        format: PixelFormat,
    ) -> Result<SurfaceId, SurfaceError> {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-ui::surface_open");
        let request = SurfaceRequest {
            role: SurfaceRole::Overlay,
            size,
            format,
        };
        let id = platform.create_surface(request)?;
        self.track_created(id, request, Some(origin))?;
        let grant_id = self.next_grant_id;
        self.next_grant_id = self.next_grant_id.saturating_add(1);
        self.verified_overlays.insert(id, grant_id);
        Ok(id)
    }

    /// Mints a non-`Copy` [`SystemDialogCap`] bound to the active overlay
    /// grant of `id` opened via [`SurfaceManager::open_overlay`].
    ///
    /// Returns [`SurfaceError::SurfaceNotFound`] if `id` is not tracked, or
    /// [`SurfaceError::PrivilegeRequired`] for any `Main`, `Popup`, `Dialog`,
    /// or externally tracked surface not approved via `open_overlay`.
    ///
    /// Trust boundary note: the display server's `PermissionDenied` on
    /// unprivileged overlay creation is the IPC privilege boundary; this
    /// capability enforces overlay-only binding and lifecycle revocation inside
    /// `kosmo-ui` and `kosmo-controls`.
    pub fn request_system_dialog_cap(
        &self,
        id: SurfaceId,
    ) -> Result<SystemDialogCap, SurfaceError> {
        let entry = self
            .surfaces
            .get(&id)
            .ok_or(SurfaceError::SurfaceNotFound)?;
        let Some(&grant_id) = self.verified_overlays.get(&id) else {
            return Err(SurfaceError::PrivilegeRequired);
        };
        if !matches!(entry.role, SurfaceRole::Overlay) {
            return Err(SurfaceError::PrivilegeRequired);
        }
        Ok(SystemDialogCap {
            surface: id,
            grant_id,
        })
    }

    /// Validates that `cap` still names a live, unrevoked `Overlay` surface
    /// grant owned by this manager, returning its [`SurfaceId`].
    ///
    /// Returns [`SurfaceError::PrivilegeRequired`] if the overlay was closed,
    /// destroyed, lost, cleared, replaced by a newer grant, or is not an
    /// `Overlay`.
    pub fn validate_system_dialog_cap(
        &self,
        cap: &SystemDialogCap,
    ) -> Result<SurfaceId, SurfaceError> {
        let Some(entry) = self.surfaces.get(&cap.surface) else {
            return Err(SurfaceError::PrivilegeRequired);
        };
        if !matches!(entry.role, SurfaceRole::Overlay) {
            return Err(SurfaceError::PrivilegeRequired);
        }
        match self.verified_overlays.get(&cap.surface) {
            Some(&grant_id) if grant_id == cap.grant_id => Ok(cap.surface),
            _ => Err(SurfaceError::PrivilegeRequired),
        }
    }

    /// Deterministically repositions and resizes an `Overlay` surface,
    /// clamping the result strictly within the output bounds.
    pub fn reposition_overlay(
        &mut self,
        id: SurfaceId,
        origin: (u32, u32),
        size: PixelSize,
    ) -> Result<DamageRect, SurfaceError> {
        let entry = self
            .surfaces
            .get_mut(&id)
            .ok_or(SurfaceError::SurfaceNotFound)?;
        if !matches!(entry.role, SurfaceRole::Overlay) {
            return Err(SurfaceError::WrongRole);
        }
        let bounds = position_overlay(origin.0, origin.1, size, self.output);
        entry.bounds = bounds;
        entry.requested_size = size;
        Ok(bounds)
    }

    fn descendants_deepest_first(&self, id: SurfaceId) -> Vec<SurfaceId> {
        if !self.surfaces.contains_key(&id) {
            return Vec::new();
        }
        let mut to_close = BTreeSet::new();
        to_close.insert(id);
        loop {
            let mut added = false;
            for (&cand, entry) in &self.surfaces {
                if !to_close.contains(&cand) && entry.parent.is_some_and(|p| to_close.contains(&p))
                {
                    to_close.insert(cand);
                    added = true;
                }
            }
            if !added {
                break;
            }
        }

        // Order deepest-first (highest depth then descending stack_rank) so
        // callers close/destroy children before parents cleanly.
        let mut closed: Vec<(usize, u64, SurfaceId)> = to_close
            .iter()
            .map(|&s| {
                let depth = self.ancestor_depth(s);
                let rank = self.surfaces.get(&s).map_or(0, |e| e.stack_rank);
                (depth, rank, s)
            })
            .collect();
        closed.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| b.1.cmp(&a.1))
                .then_with(|| a.2.cmp(&b.2))
        });
        closed.into_iter().map(|(_, _, s)| s).collect()
    }

    /// Removes `id` and every descendant surface whose parent chain passes
    /// through `id` (cascade closure), revoking any overlay system-dialog
    /// grants and returning all closed surfaces in deterministic deepest-first
    /// order (`children` before `id`).
    pub fn close_surface(&mut self, id: SurfaceId) -> Vec<SurfaceId> {
        let result = self.descendants_deepest_first(id);
        for &s in &result {
            self.surfaces.remove(&s);
            self.verified_overlays.remove(&s);
        }
        result
    }

    /// Handles a platform surface-closed notification for `id`, cascading
    /// closure to descendants and revoking any overlay system-dialog grants.
    pub fn on_surface_closed(&mut self, id: SurfaceId) -> Vec<SurfaceId> {
        self.close_surface(id)
    }

    /// Handles a platform surface-lost notification for `id` (for example on
    /// server disconnect/epoch change), cascading removal to descendants and
    /// revoking any overlay system-dialog grants.
    pub fn on_surface_lost(&mut self, id: SurfaceId) -> Vec<SurfaceId> {
        self.close_surface(id)
    }

    /// Clears all tracked surfaces and revokes every outstanding overlay
    /// system-dialog grant.
    pub fn clear(&mut self) {
        self.surfaces.clear();
        self.verified_overlays.clear();
    }

    /// Destroys `id` and every descendant surface deepest-first on `platform`,
    /// removing each surface from the manager and closing it in `runtime` via
    /// [`Runtime::close_surface`] only after `platform.destroy_surface`
    /// succeeds.
    ///
    /// Partial-completion semantics: if `platform.destroy_surface` returns an
    /// error partway through a multi-surface cascade, every descendant already
    /// destroyed on `platform` has already been removed from the manager and
    /// closed in `runtime`, while the failing surface and its remaining
    /// ancestors stay tracked so manager and runtime state never move ahead of
    /// the platform.
    pub fn destroy_surface<A: App, P: SurfacePort>(
        &mut self,
        platform: &mut P,
        runtime: &mut Runtime<A>,
        id: SurfaceId,
    ) -> Result<Vec<SurfaceId>, SurfaceError> {
        let order = self.descendants_deepest_first(id);
        let mut destroyed = Vec::with_capacity(order.len());
        for s in order {
            platform.destroy_surface(s)?;
            self.surfaces.remove(&s);
            self.verified_overlays.remove(&s);
            runtime.close_surface(s);
            destroyed.push(s);
        }
        Ok(destroyed)
    }

    /// Returns all live surfaces in deterministic bottom-to-top stacking
    /// order:
    ///
    /// 1. `Main` surfaces (`band = 0`);
    /// 2. Application `Dialog` and non-overlay `Popup` surfaces (`band = 1`,
    ///    always ordered with every parent strictly below its children);
    /// 3. System `Overlay` surfaces and popups rooted under an `Overlay`
    ///    (`band = 2`, strictly above every `Main` and `AppDialog`).
    pub fn stacking_order(&self) -> Vec<SurfaceId> {
        let mut items: Vec<(u8, usize, u64, SurfaceId)> = self
            .surfaces
            .values()
            .map(|entry| {
                let band = self.stack_band(entry);
                let depth = self.ancestor_depth(entry.id);
                (band, depth, entry.stack_rank, entry.id)
            })
            .collect();
        items.sort();
        items.into_iter().map(|(_, _, _, id)| id).collect()
    }

    /// Returns `Some(true)` when `upper` stacks strictly above `lower` in
    /// [`SurfaceManager::stacking_order`], `Some(false)` otherwise, or `None`
    /// if either surface is not tracked.
    pub fn is_above(&self, upper: SurfaceId, lower: SurfaceId) -> Option<bool> {
        let order = self.stacking_order();
        let pos_u = order.iter().position(|&id| id == upper)?;
        let pos_l = order.iter().position(|&id| id == lower)?;
        Some(pos_u > pos_l)
    }

    fn stack_band(&self, entry: &ManagedSurface) -> u8 {
        match entry.role {
            SurfaceRole::Main => 0,
            SurfaceRole::Overlay => 2,
            SurfaceRole::Popup { .. } if self.has_overlay_ancestor(entry.id) => 2,
            SurfaceRole::Popup { .. } | SurfaceRole::Dialog { .. } => 1,
            _ => 1,
        }
    }

    fn has_overlay_ancestor(&self, start: SurfaceId) -> bool {
        let mut cursor = Some(start);
        let mut visited = BTreeSet::new();
        while let Some(id) = cursor {
            if !visited.insert(id) {
                break;
            }
            let Some(entry) = self.surfaces.get(&id) else {
                break;
            };
            if matches!(entry.role, SurfaceRole::Overlay) {
                return true;
            }
            cursor = entry.parent;
        }
        false
    }

    fn ancestor_depth(&self, start: SurfaceId) -> usize {
        let mut depth = 0_usize;
        let mut cursor = self.surfaces.get(&start).and_then(|e| e.parent);
        let mut visited = BTreeSet::new();
        visited.insert(start);
        while let Some(id) = cursor {
            if !visited.insert(id) {
                break;
            }
            depth += 1;
            cursor = self.surfaces.get(&id).and_then(|e| e.parent);
        }
        depth
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn size(w: u32, h: u32) -> PixelSize {
        PixelSize::new(w, h).unwrap()
    }

    fn rect(x: u32, y: u32, w: u32, h: u32) -> DamageRect {
        DamageRect::new(x, y, w, h).unwrap()
    }

    #[test]
    fn popup_positions_below_anchor_flips_above_and_clamps_to_output() {
        let out = size(100, 80);
        let main = rect(0, 0, 100, 80);
        // Fits below anchor (10, 10, 20x10) -> placed at (10, 20, 30x20).
        assert_eq!(
            position_popup(main, rect(10, 10, 20, 10), size(30, 20), out),
            rect(10, 20, 30, 20)
        );
        // Overflows bottom (anchor y=65, h=10 -> below=75, popup h=20 > 80) -> flips above to y=45.
        assert_eq!(
            position_popup(main, rect(85, 65, 10, 10), size(30, 20), out),
            rect(70, 45, 30, 20)
        );
        // Oversized popup clamps width/height to output.
        assert_eq!(
            position_popup(main, rect(0, 0, 10, 10), size(200, 200), out),
            rect(0, 0, 100, 80)
        );
    }

    #[test]
    fn stacking_order_keeps_overlay_above_dialog_and_rejects_dialog_under_overlay() {
        let out = size(128, 96);
        let mut mgr = SurfaceManager::new(out);
        let main = SurfaceId::new(1);
        let overlay = SurfaceId::new(2);
        let dialog = SurfaceId::new(3);
        let popup_on_overlay = SurfaceId::new(4);
        let bad_dialog = SurfaceId::new(5);

        mgr.track_created(
            main,
            SurfaceRequest {
                role: SurfaceRole::Main,
                size: out,
                format: PixelFormat::Rgba8Premul,
            },
            None,
        )
        .unwrap();
        // Create overlay BEFORE dialog; overlay must STILL stack strictly above dialog!
        mgr.track_created(
            overlay,
            SurfaceRequest {
                role: SurfaceRole::Overlay,
                size: size(64, 16),
                format: PixelFormat::Rgba8Premul,
            },
            Some((0, 0)),
        )
        .unwrap();
        mgr.track_created(
            dialog,
            SurfaceRequest {
                role: SurfaceRole::Dialog {
                    parent: Some(main),
                    modal: true,
                },
                size: size(48, 32),
                format: PixelFormat::Rgba8Premul,
            },
            None,
        )
        .unwrap();
        assert_eq!(mgr.is_above(overlay, dialog), Some(true));
        assert_eq!(mgr.is_above(dialog, overlay), Some(false));
        assert_eq!(mgr.is_above(dialog, main), Some(true));
        assert_eq!(mgr.stacking_order(), vec![main, dialog, overlay]);

        // Direct Dialog parented to Overlay is refused.
        assert_eq!(
            mgr.track_created(
                bad_dialog,
                SurfaceRequest {
                    role: SurfaceRole::Dialog {
                        parent: Some(overlay),
                        modal: false,
                    },
                    size: size(32, 24),
                    format: PixelFormat::Rgba8Premul,
                },
                None,
            ),
            Err(SurfaceError::DialogUnderOverlay)
        );

        // Dialog parented to a Popup descendant of Overlay is also refused.
        mgr.track_created(
            popup_on_overlay,
            SurfaceRequest {
                role: SurfaceRole::Popup {
                    parent: overlay,
                    anchor: rect(4, 4, 8, 8),
                },
                size: size(24, 16),
                format: PixelFormat::Rgba8Premul,
            },
            None,
        )
        .unwrap();
        assert_eq!(
            mgr.track_created(
                bad_dialog,
                SurfaceRequest {
                    role: SurfaceRole::Dialog {
                        parent: Some(popup_on_overlay),
                        modal: false,
                    },
                    size: size(32, 24),
                    format: PixelFormat::Rgba8Premul,
                },
                None,
            ),
            Err(SurfaceError::DialogUnderOverlay)
        );
    }

    #[test]
    fn closing_parent_popup_cascades_deepest_first_to_nested_children() {
        let out = size(128, 96);
        let mut mgr = SurfaceManager::new(out);
        let main = SurfaceId::new(1);
        let p_a = SurfaceId::new(2);
        let p_b = SurfaceId::new(3);

        mgr.track_created(
            main,
            SurfaceRequest {
                role: SurfaceRole::Main,
                size: out,
                format: PixelFormat::Rgba8Premul,
            },
            None,
        )
        .unwrap();
        mgr.track_created(
            p_a,
            SurfaceRequest {
                role: SurfaceRole::Popup {
                    parent: main,
                    anchor: rect(4, 4, 12, 8),
                },
                size: size(40, 24),
                format: PixelFormat::Rgba8Premul,
            },
            None,
        )
        .unwrap();
        mgr.track_created(
            p_b,
            SurfaceRequest {
                role: SurfaceRole::Popup {
                    parent: p_a,
                    anchor: rect(4, 4, 12, 8),
                },
                size: size(24, 16),
                format: PixelFormat::Rgba8Premul,
            },
            None,
        )
        .unwrap();
        assert_eq!(mgr.stacking_order(), vec![main, p_a, p_b]);
        assert_eq!(mgr.close_surface(p_a), vec![p_b, p_a]);
        assert!(mgr.contains(main));
        assert!(!mgr.contains(p_a));
        assert!(!mgr.contains(p_b));
    }

    #[test]
    fn set_output_shrink_then_grow_restores_requested_surface_size() {
        let mut mgr = SurfaceManager::new(size(128, 96));
        let overlay = SurfaceId::new(1);
        mgr.track_created(
            overlay,
            SurfaceRequest {
                role: SurfaceRole::Overlay,
                size: size(120, 20),
                format: PixelFormat::Rgba8Premul,
            },
            Some((0, 0)),
        )
        .unwrap();
        assert_eq!(mgr.bounds(overlay), Some(rect(0, 0, 120, 20)));

        mgr.set_output(size(80, 64));
        assert_eq!(mgr.bounds(overlay), Some(rect(0, 0, 80, 20)));

        mgr.set_output(size(128, 96));
        assert_eq!(mgr.bounds(overlay), Some(rect(0, 0, 120, 20)));
    }
}
