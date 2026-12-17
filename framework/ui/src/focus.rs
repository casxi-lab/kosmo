//! Platform events as the round function takes them, two-level effective
//! focus generations, held-key tracking, and the focus check in front of
//! dispatch.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use kosmo_types::{Epoch, FocusGen, HidUsage, KeyEvent};

// The identity of a surface and the focus stamp belong to the platform
// interface, which reports them; the round function takes them as they are.
pub use kosmo_platform::{Stamp, SurfaceId};

/// Intra-surface region focus generation managed by the framework.
///
/// Advances monotonically whenever focus moves between regions inside a
/// surface or a region is destroyed, and never wraps past `u64::MAX`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct RegionGen(u64);

impl RegionGen {
    /// Initial region focus generation (`0`).
    pub const INITIAL: RegionGen = RegionGen(0);

    /// Constructs a region focus generation from `value`.
    pub const fn new(value: u64) -> RegionGen {
        RegionGen(value)
    }

    /// Returns the numeric value of the region focus generation.
    pub const fn get(self) -> u64 {
        self.0
    }

    /// Returns the next strictly greater generation, or `None` when the
    /// counter has reached `u64::MAX` (refuses to wrap).
    pub const fn next(self) -> Option<RegionGen> {
        match self.0.checked_add(1) {
            Some(next) => Some(RegionGen(next)),
            None => None,
        }
    }
}

/// Effective two-level focus generation synthesized from the display server's
/// window-level `(Epoch, FocusGen)` stamp and the framework's intra-surface
/// [`RegionGen`].
///
/// A key event is valid for dispatch only when all three components match the
/// active surface's current effective generation and the surface holds focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EffectiveGen {
    /// Display server instance epoch.
    pub epoch: Epoch,
    /// Window-level surface focus generation from the display server.
    pub surface: FocusGen,
    /// Framework-level intra-surface region focus generation.
    pub region: RegionGen,
}

impl EffectiveGen {
    /// Synthesizes an effective generation from `epoch`, `surface`, and
    /// `region`.
    pub const fn new(epoch: Epoch, surface: FocusGen, region: RegionGen) -> EffectiveGen {
        EffectiveGen {
            epoch,
            surface,
            region,
        }
    }

    /// Synthesizes an effective generation from a platform [`Stamp`] and a
    /// framework [`RegionGen`].
    pub const fn from_stamp(stamp: Stamp, region: RegionGen) -> EffectiveGen {
        EffectiveGen {
            epoch: stamp.epoch,
            surface: stamp.generation,
            region,
        }
    }

    /// Returns the window-level platform [`Stamp`] component.
    pub const fn stamp(self) -> Stamp {
        Stamp::new(self.epoch, self.surface)
    }
}

/// Focus transition delivered to a region when focus enters or leaves it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FocusEvent {
    /// The region gained focus under this effective generation.
    Gained(EffectiveGen),
    /// The region lost focus under this effective generation; any keys held
    /// while it was focused are treated as synthetically released.
    Lost(EffectiveGen),
}

/// A platform event of a round, in the order the platform delivered it.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// A delivered key event for a surface, with its focus stamp.
    Key {
        /// The surface.
        surface: SurfaceId,
        /// The focus stamp.
        stamp: Stamp,
        /// The key event.
        event: KeyEvent,
    },
    /// The surface gained focus with this stamp.
    FocusIn {
        /// The surface.
        surface: SurfaceId,
        /// The focus stamp.
        stamp: Stamp,
    },
    /// The surface lost the focus that it gained with this stamp.
    FocusOut {
        /// The surface.
        surface: SurfaceId,
        /// The focus stamp.
        stamp: Stamp,
    },
    /// Focus moved to a different region within `surface`, advancing its
    /// [`RegionGen`].
    RegionFocusChanged {
        /// The surface whose region focus changed.
        surface: SurfaceId,
    },
    /// The surface was lost under a display server restart or reconnection
    /// whose new instance epoch is `new_epoch`.
    SurfaceLost {
        /// The lost surface.
        surface: SurfaceId,
        /// The epoch of the new display server instance.
        new_epoch: Epoch,
    },
    /// An auxiliary surface was closed by the platform or compositor.
    SurfaceClosed {
        /// The closed surface.
        surface: SurfaceId,
    },
}

impl Event {
    /// The surface targeted by this event.
    pub(crate) const fn surface(self) -> SurfaceId {
        match self {
            Event::Key { surface, .. }
            | Event::FocusIn { surface, .. }
            | Event::FocusOut { surface, .. }
            | Event::RegionFocusChanged { surface }
            | Event::SurfaceLost { surface, .. }
            | Event::SurfaceClosed { surface } => surface,
        }
    }
}

/// Why the focus check dropped a key event.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Dropped {
    /// Its epoch differs from the epoch of the surface's latest focus in.
    Epoch,
    /// Its focus generation differs from the generation of the surface's
    /// latest focus in.
    Generation,
    /// Its region generation differs from the surface's current region
    /// generation.
    RegionGeneration,
    /// Its surface does not hold focus.
    NoFocus,
}

impl fmt::Display for Dropped {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Dropped::Epoch => "epoch",
            Dropped::Generation => "generation",
            Dropped::RegionGeneration => "region-generation",
            Dropped::NoFocus => "no-focus",
        })
    }
}

/// Outcome of closing a surface in [`FocusTable::surface_closed`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct SurfaceClosedOutcome {
    /// Whether the closed surface held focus at closure time.
    pub(crate) had_focus: bool,
    /// Keys that were held on the closed surface and synthetically released.
    pub(crate) released_keys: Vec<HidUsage>,
    /// Nearest surviving parent/ancestor surface that regained focus, if any.
    pub(crate) restored_surface: Option<SurfaceId>,
    /// Updated [`RegionGen`] of `restored_surface`, or `None` if it was
    /// already saturated at `u64::MAX` (or if no surface was restored).
    pub(crate) restored_region_gen: Option<RegionGen>,
    /// Keys synthetically released on `restored_surface` during focus return.
    pub(crate) restored_released_keys: Vec<HidUsage>,
}

/// For each surface, the stamp of its latest focus in, whether it holds
/// focus, its monotonic intra-surface [`RegionGen`], optional parent surface
/// for focus return on closure, currently held keys, and keys synthetically
/// released on departure that must block trailing `Repeat`/`LongPress`/orphan
/// `Release` events until a fresh `Press` arrives.
#[derive(Debug, Default)]
pub(crate) struct FocusTable {
    surfaces: BTreeMap<SurfaceId, (Stamp, bool)>,
    regions: BTreeMap<SurfaceId, RegionGen>,
    parents: BTreeMap<SurfaceId, SurfaceId>,
    held_keys: BTreeMap<SurfaceId, BTreeSet<HidUsage>>,
    suppressed_keys: BTreeMap<SurfaceId, BTreeSet<HidUsage>>,
    active: Option<SurfaceId>,
}

impl FocusTable {
    /// Records `parent` as the parent surface of `child` so closing `child`
    /// while focused returns focus along its surviving parent chain.
    pub(crate) fn register_parent(&mut self, child: SurfaceId, parent: SurfaceId) {
        if child != parent {
            self.parents.insert(child, parent);
        }
    }

    /// The surface gained focus with `stamp`.
    ///
    /// Enforces single-focus-holder semantics: if another surface previously
    /// held focus, its hold flag is revoked and its held keys are drained and
    /// returned as synthetic releases so no inactive surface can accept keys
    /// or retain stuck keys.
    pub(crate) fn enter(&mut self, surface: SurfaceId, stamp: Stamp) -> Vec<(SurfaceId, HidUsage)> {
        let mut released = Vec::new();
        if let Some(prev) = self.active
            && prev != surface
        {
            if let Some((_, holds)) = self.surfaces.get_mut(&prev) {
                *holds = false;
            }
            for usage in self.clear_held_keys(prev) {
                released.push((prev, usage));
            }
        }
        self.surfaces.insert(surface, (stamp, true));
        self.regions.entry(surface).or_insert(RegionGen::INITIAL);
        self.active = Some(surface);
        released
    }

    /// The surface lost the focus of `stamp`. A focus out with another
    /// stamp than the latest focus in is stale and changes nothing; the
    /// result says whether it applied and lists any keys synthetically
    /// released on departure.
    pub(crate) fn leave(&mut self, surface: SurfaceId, stamp: Stamp) -> (bool, Vec<HidUsage>) {
        let applied = match self.surfaces.get_mut(&surface) {
            Some((current, holds)) if *current == stamp => {
                *holds = false;
                true
            }
            _ => false,
        };
        if !applied {
            return (false, Vec::new());
        }
        let released = self.clear_held_keys(surface);
        if self.active == Some(surface) {
            self.active = self
                .surfaces
                .iter()
                .find_map(|(&id, &(_, holds))| holds.then_some(id));
        }
        (true, released)
    }

    /// Records that `surface` was lost under a display server transition to
    /// `new_epoch`, clearing focus and held keys while updating the surface's
    /// known epoch so stale-epoch events are rejected with [`Dropped::Epoch`].
    pub(crate) fn surface_lost(&mut self, surface: SurfaceId, new_epoch: Epoch) -> Vec<HidUsage> {
        let released = self.clear_held_keys(surface);
        self.suppressed_keys.remove(&surface);
        self.surfaces
            .insert(surface, (Stamp::new(new_epoch, FocusGen::new(0)), false));
        if self.active == Some(surface) {
            self.active = self
                .surfaces
                .iter()
                .find_map(|(&id, &(_, holds))| holds.then_some(id));
        }
        released
    }

    /// Removes a closed auxiliary `surface` from focus tracking, clears any
    /// held keys on it, reparents any children targeting it to its own parent,
    /// and — when it held focus — performs a local focus return to the nearest
    /// surviving ancestor surface along the parent chain (re-enabling that
    /// ancestor with its stored stamp and advancing its [`RegionGen`] when
    /// below `u64::MAX`).
    ///
    /// Callers that initiate surface destruction from the application side
    /// should use [`SurfaceManager::destroy_surface`](crate::SurfaceManager::destroy_surface)
    /// or [`Runtime::close_surface`](crate::Runtime::close_surface) so
    /// destroyed parent surfaces are cleared from the runtime before any child
    /// closes.
    pub(crate) fn surface_closed(&mut self, surface: SurfaceId) -> SurfaceClosedOutcome {
        let released_keys = self.clear_held_keys(surface);
        self.suppressed_keys.remove(&surface);
        let had_focus = self
            .surfaces
            .remove(&surface)
            .is_some_and(|(_, holds)| holds)
            || self.active == Some(surface);
        let parent_start = self.parents.remove(&surface);
        // Reparent any child surfaces whose parent was `surface` onto
        // `parent_start` so grandchildren keep their surviving ancestor chain
        // when surfaces close parent-before-child.
        match parent_start {
            Some(grandparent) => {
                for parent in self.parents.values_mut() {
                    if *parent == surface {
                        *parent = grandparent;
                    }
                }
                self.parents.retain(|child, parent| child != parent);
            }
            None => {
                self.parents.retain(|_, parent| *parent != surface);
            }
        }

        let mut restored_surface = None;
        let mut restored_region_gen = None;
        let mut restored_released_keys = Vec::new();
        if had_focus {
            // Walk parent chain (bounded by parent table length) for a
            // surviving surface that already has a focus record.
            let mut next = parent_start;
            let mut visited = BTreeSet::new();
            while let Some(candidate) = next {
                if !visited.insert(candidate) {
                    break;
                }
                if let Some((_, holds)) = self.surfaces.get_mut(&candidate) {
                    *holds = true;
                    self.active = Some(candidate);
                    match self.advance_region(candidate) {
                        Some((next_gen, parent_released)) => {
                            restored_region_gen = Some(next_gen);
                            restored_released_keys = parent_released;
                        }
                        None => {
                            restored_released_keys = self.clear_held_keys(candidate);
                        }
                    }
                    restored_surface = Some(candidate);
                    break;
                }
                next = self.parents.get(&candidate).copied();
            }
            if restored_surface.is_none() {
                self.active = self
                    .surfaces
                    .iter()
                    .find_map(|(&id, &(_, holds))| holds.then_some(id));
            }
        }
        SurfaceClosedOutcome {
            had_focus,
            released_keys,
            restored_surface,
            restored_region_gen,
            restored_released_keys,
        }
    }

    /// Records that `usage` was pressed on `surface`, clearing any prior
    /// synthetic-release suppression for that usage.
    pub(crate) fn record_key_press(&mut self, surface: SurfaceId, usage: HidUsage) {
        if let Some(suppressed) = self.suppressed_keys.get_mut(&surface) {
            suppressed.remove(&usage);
            if suppressed.is_empty() {
                self.suppressed_keys.remove(&surface);
            }
        }
        self.held_keys.entry(surface).or_default().insert(usage);
    }

    /// Returns `true` when `usage` is currently held on `surface`.
    pub(crate) fn is_key_held(&self, surface: SurfaceId, usage: HidUsage) -> bool {
        self.held_keys
            .get(&surface)
            .is_some_and(|keys| keys.contains(&usage))
    }

    /// Returns `true` when `usage` was synthetically released on `surface` and
    /// has not yet seen a fresh press.
    pub(crate) fn is_key_suppressed(&self, surface: SurfaceId, usage: HidUsage) -> bool {
        self.suppressed_keys
            .get(&surface)
            .is_some_and(|keys| keys.contains(&usage))
    }

    /// Consumes a suppression entry for `usage` on `surface` when a trailing
    /// physical release arrives after synthetic release; returns `true` if
    /// `usage` was suppressed.
    pub(crate) fn consume_suppressed_release(
        &mut self,
        surface: SurfaceId,
        usage: HidUsage,
    ) -> bool {
        let Some(suppressed) = self.suppressed_keys.get_mut(&surface) else {
            return false;
        };
        let removed = suppressed.remove(&usage);
        if suppressed.is_empty() {
            self.suppressed_keys.remove(&surface);
        }
        removed
    }

    /// Records that `usage` was released on `surface`, returning `true` when
    /// `usage` was previously held.
    pub(crate) fn record_key_release(&mut self, surface: SurfaceId, usage: HidUsage) -> bool {
        let Some(keys) = self.held_keys.get_mut(&surface) else {
            return false;
        };
        let removed = keys.remove(&usage);
        if keys.is_empty() {
            self.held_keys.remove(&surface);
        }
        removed
    }

    /// Drains and returns all currently held keys for `surface` in sorted
    /// order, marking them suppressed so trailing repeats, long-presses, or
    /// orphan releases from the departed focus epoch/region are rejected until
    /// a fresh press arrives.
    pub(crate) fn clear_held_keys(&mut self, surface: SurfaceId) -> Vec<HidUsage> {
        let released: Vec<HidUsage> = self
            .held_keys
            .remove(&surface)
            .map(|keys| keys.into_iter().collect())
            .unwrap_or_default();
        if !released.is_empty() {
            self.suppressed_keys
                .entry(surface)
                .or_default()
                .extend(released.iter().copied());
        }
        released
    }

    /// Returns the currently held keys for `surface` in sorted order.
    pub(crate) fn held_keys(&self, surface: SurfaceId) -> Vec<HidUsage> {
        self.held_keys
            .get(&surface)
            .map(|keys| keys.iter().copied().collect())
            .unwrap_or_default()
    }

    /// Returns the keys currently suppressed on `surface` after synthetic
    /// release (awaiting a fresh `Press` or trailing `Release`), in sorted
    /// order.
    pub(crate) fn suppressed_keys(&self, surface: SurfaceId) -> Vec<HidUsage> {
        self.suppressed_keys
            .get(&surface)
            .map(|keys| keys.iter().copied().collect())
            .unwrap_or_default()
    }

    /// The currently active focused surface, if any.
    pub(crate) fn active_surface(&self) -> Option<SurfaceId> {
        self.active
    }

    /// The stamp of the surface's latest focus in, and whether it holds
    /// focus.
    pub(crate) fn get(&self, surface: SurfaceId) -> Option<(Stamp, bool)> {
        self.surfaces.get(&surface).copied()
    }

    /// The surface's current monotonic [`RegionGen`] (`RegionGen::INITIAL`
    /// before any region focus move).
    pub(crate) fn region_gen(&self, surface: SurfaceId) -> RegionGen {
        self.regions
            .get(&surface)
            .copied()
            .unwrap_or(RegionGen::INITIAL)
    }

    /// Seeds `surface`'s [`RegionGen`] when it is still at [`RegionGen::INITIAL`]
    /// and `region` is strictly greater, preserving monotonicity when attaching
    /// a [`FocusManager`](crate::FocusManager) initialized at a specific
    /// generation.
    pub(crate) fn seed_region_gen(&mut self, surface: SurfaceId, region: RegionGen) {
        if self.region_gen(surface) == RegionGen::INITIAL && region > RegionGen::INITIAL {
            self.regions.insert(surface, region);
        }
    }

    /// The effective focus triple `(Epoch, FocusGen, RegionGen)` and whether
    /// `surface` currently holds focus.
    pub(crate) fn effective(
        &self,
        surface: SurfaceId,
    ) -> Option<(Epoch, FocusGen, RegionGen, bool)> {
        let &(stamp, holds) = self.surfaces.get(&surface)?;
        Some((
            stamp.epoch,
            stamp.generation,
            self.region_gen(surface),
            holds,
        ))
    }

    /// The synthesized [`EffectiveGen`] of `surface` and whether it currently
    /// holds focus.
    pub(crate) fn effective_gen(&self, surface: SurfaceId) -> Option<(EffectiveGen, bool)> {
        let &(stamp, holds) = self.surfaces.get(&surface)?;
        Some((
            EffectiveGen::from_stamp(stamp, self.region_gen(surface)),
            holds,
        ))
    }

    /// Advances `surface`'s [`RegionGen`] by 1 and clears any keys held in the
    /// departed region, returning `None` without changing state if it has
    /// already reached `u64::MAX`.
    pub(crate) fn advance_region(
        &mut self,
        surface: SurfaceId,
    ) -> Option<(RegionGen, Vec<HidUsage>)> {
        let current = self.region_gen(surface);
        let next = current.next()?;
        self.regions.insert(surface, next);
        let released = self.clear_held_keys(surface);
        Some((next, released))
    }

    /// Checks the effective focus triple `(Epoch, FocusGen, RegionGen)` of a
    /// key event for `surface`: its epoch, then its focus generation, then
    /// its region generation, then whether the surface holds focus.
    pub(crate) fn check(
        &self,
        surface: SurfaceId,
        stamp: Stamp,
        region_gen: RegionGen,
    ) -> Result<(), Dropped> {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-ui::focus_check");
        let Some(&(current, holds)) = self.surfaces.get(&surface) else {
            return Err(Dropped::NoFocus);
        };
        if stamp.epoch != current.epoch {
            Err(Dropped::Epoch)
        } else if stamp.generation != current.generation {
            Err(Dropped::Generation)
        } else if region_gen != self.region_gen(surface) {
            Err(Dropped::RegionGeneration)
        } else if holds {
            Ok(())
        } else {
            Err(Dropped::NoFocus)
        }
    }

    #[cfg(test)]
    pub(crate) fn set_region_gen(&mut self, surface: SurfaceId, region_gen: RegionGen) {
        self.regions.insert(surface, region_gen);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn region_gen_is_monotonic_and_refuses_wrap_at_u64_max() {
        assert_eq!(RegionGen::INITIAL.get(), 0);
        assert_eq!(RegionGen::INITIAL.next(), Some(RegionGen::new(1)));
        assert_eq!(
            RegionGen::new(u64::MAX - 1).next(),
            Some(RegionGen::new(u64::MAX))
        );
        assert_eq!(RegionGen::new(u64::MAX).next(), None);
    }

    #[test]
    fn focus_table_checks_effective_triple_and_saturation() {
        let mut table = FocusTable::default();
        let s = SurfaceId::new(1);
        let st = Stamp::new(Epoch::new(2), FocusGen::new(5));

        assert_eq!(
            table.check(s, st, RegionGen::INITIAL),
            Err(Dropped::NoFocus)
        );
        table.enter(s, st);
        assert_eq!(
            table.effective(s),
            Some((Epoch::new(2), FocusGen::new(5), RegionGen::INITIAL, true))
        );
        assert_eq!(
            table.effective_gen(s),
            Some((EffectiveGen::from_stamp(st, RegionGen::INITIAL), true))
        );
        assert_eq!(table.check(s, st, RegionGen::INITIAL), Ok(()));

        // Epoch checked before FocusGen and RegionGen.
        assert_eq!(
            table.check(
                s,
                Stamp::new(Epoch::new(1), FocusGen::new(99)),
                RegionGen::new(99)
            ),
            Err(Dropped::Epoch)
        );
        // FocusGen checked before RegionGen.
        assert_eq!(
            table.check(
                s,
                Stamp::new(Epoch::new(2), FocusGen::new(4)),
                RegionGen::new(99)
            ),
            Err(Dropped::Generation)
        );

        // Advancing RegionGen invalidates the previous RegionGen and clears held keys.
        let key_a = HidUsage::new(0x07, 0x04);
        table.record_key_press(s, key_a);
        assert_eq!(table.held_keys(s), vec![key_a]);
        let (r1, released) = table.advance_region(s).unwrap();
        assert_eq!(r1, RegionGen::new(1));
        assert_eq!(released, vec![key_a]);
        assert!(table.held_keys(s).is_empty());
        assert_eq!(
            table.check(s, st, RegionGen::INITIAL),
            Err(Dropped::RegionGeneration)
        );
        assert_eq!(table.check(s, st, r1), Ok(()));

        // FocusOut preserves monotonic RegionGen across re-entry and clears held keys.
        table.record_key_press(s, key_a);
        assert_eq!(table.leave(s, st), (true, vec![key_a]));
        assert!(table.held_keys(s).is_empty());
        assert_eq!(table.check(s, st, r1), Err(Dropped::NoFocus));
        assert_eq!(
            table.check(s, st, RegionGen::INITIAL),
            Err(Dropped::RegionGeneration)
        );
        let st2 = Stamp::new(Epoch::new(2), FocusGen::new(6));
        table.enter(s, st2);
        assert_eq!(table.region_gen(s), r1);
        assert_eq!(
            table.check(s, st2, RegionGen::INITIAL),
            Err(Dropped::RegionGeneration)
        );
        assert_eq!(table.check(s, st2, r1), Ok(()));

        // Saturation at u64::MAX refuses increment without wrapping.
        table.set_region_gen(s, RegionGen::new(u64::MAX));
        assert_eq!(table.advance_region(s), None);
        assert_eq!(table.region_gen(s), RegionGen::new(u64::MAX));
    }

    #[test]
    fn surface_lost_rejects_old_epoch_keys_with_dropped_epoch() {
        let mut table = FocusTable::default();
        let s = SurfaceId::new(1);
        let old_stamp = Stamp::new(Epoch::new(1), FocusGen::new(3));
        let key_a = HidUsage::new(0x07, 0x04);
        table.enter(s, old_stamp);
        table.record_key_press(s, key_a);
        assert_eq!(table.check(s, old_stamp, RegionGen::INITIAL), Ok(()));

        assert_eq!(table.surface_lost(s, Epoch::new(2)), vec![key_a]);
        assert!(table.held_keys(s).is_empty());
        assert_eq!(
            table.check(s, old_stamp, RegionGen::INITIAL),
            Err(Dropped::Epoch)
        );
        assert_eq!(
            table.check(
                s,
                Stamp::new(Epoch::new(2), FocusGen::new(0)),
                RegionGen::INITIAL
            ),
            Err(Dropped::NoFocus)
        );
    }

    #[test]
    fn surface_closed_clears_focus_releases_keys_and_returns_to_parent() {
        let mut table = FocusTable::default();
        let main = SurfaceId::new(1);
        let popup = SurfaceId::new(2);
        let key_a = HidUsage::new(0x07, 0x04);
        let key_b = HidUsage::new(0x07, 0x05);
        let st_main = Stamp::new(Epoch::new(1), FocusGen::new(1));
        let st_popup = Stamp::new(Epoch::new(1), FocusGen::new(2));

        table.register_parent(popup, main);
        table.enter(main, st_main);
        table.record_key_press(main, key_a);
        // Entering popup clears main's held keys.
        assert_eq!(table.enter(popup, st_popup), vec![(main, key_a)]);
        assert!(table.held_keys(main).is_empty());

        table.record_key_press(popup, key_b);
        let outcome = table.surface_closed(popup);
        assert!(outcome.had_focus);
        assert_eq!(outcome.released_keys, vec![key_b]);
        assert_eq!(outcome.restored_surface, Some(main));
        assert_eq!(outcome.restored_region_gen, Some(RegionGen::new(1)));
        assert!(outcome.restored_released_keys.is_empty());
        assert!(table.held_keys(popup).is_empty());
        assert_eq!(table.get(popup), None);
        assert_eq!(
            table.check(popup, st_popup, RegionGen::INITIAL),
            Err(Dropped::NoFocus)
        );
        assert_eq!(table.active_surface(), Some(main));
        assert_eq!(table.region_gen(main), RegionGen::new(1));
        assert_eq!(table.check(main, st_main, RegionGen::new(1)), Ok(()));
        assert_eq!(
            table.check(main, st_main, RegionGen::INITIAL),
            Err(Dropped::RegionGeneration)
        );
    }

    #[test]
    fn enter_revokes_previous_surface_focus_and_blocks_inactive_keys() {
        let mut table = FocusTable::default();
        let s0 = SurfaceId::new(1);
        let s1 = SurfaceId::new(2);
        let st0 = Stamp::new(Epoch::new(1), FocusGen::new(1));
        let st1 = Stamp::new(Epoch::new(1), FocusGen::new(2));
        let key_k = HidUsage::new(0x07, 0x0e);

        table.enter(s0, st0);
        table.record_key_press(s0, key_k);
        assert_eq!(table.enter(s1, st1), vec![(s0, key_k)]);

        // Previous surface s0 no longer holds focus and rejects keys with NoFocus.
        assert_eq!(table.get(s0), Some((st0, false)));
        assert!(table.held_keys(s0).is_empty());
        assert_eq!(
            table.check(s0, st0, RegionGen::INITIAL),
            Err(Dropped::NoFocus)
        );
        assert_eq!(table.active_surface(), Some(s1));
        assert_eq!(table.check(s1, st1, RegionGen::INITIAL), Ok(()));
    }

    #[test]
    fn closing_intermediate_parent_reparents_grandchild_for_focus_return() {
        let mut table = FocusTable::default();
        let main = SurfaceId::new(1);
        let mid = SurfaceId::new(2);
        let leaf = SurfaceId::new(3);
        let st_main = Stamp::new(Epoch::new(1), FocusGen::new(1));
        let st_mid = Stamp::new(Epoch::new(1), FocusGen::new(2));
        let st_leaf = Stamp::new(Epoch::new(1), FocusGen::new(3));

        table.register_parent(mid, main);
        table.register_parent(leaf, mid);
        table.enter(main, st_main);
        table.enter(mid, st_mid);
        table.enter(leaf, st_leaf);

        // Close intermediate parent `mid` before `leaf`: `leaf` stays focused
        // and reparents onto `main`.
        let mid_closed = table.surface_closed(mid);
        assert!(!mid_closed.had_focus);
        assert_eq!(mid_closed.restored_surface, None);
        assert_eq!(table.active_surface(), Some(leaf));

        // Now close `leaf`: focus returns along reparented chain to `main`.
        let leaf_closed = table.surface_closed(leaf);
        assert!(leaf_closed.had_focus);
        assert_eq!(leaf_closed.restored_surface, Some(main));
        assert_eq!(leaf_closed.restored_region_gen, Some(RegionGen::new(1)));
        assert_eq!(table.active_surface(), Some(main));
        assert_eq!(table.region_gen(main), RegionGen::new(1));
        assert_eq!(table.check(main, st_main, RegionGen::new(1)), Ok(()));
    }
}
