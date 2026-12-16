//! Platform events as the round function takes them, and the focus check
//! in front of dispatch.

use std::collections::BTreeMap;
use std::fmt;

use kosmo_types::{Epoch, FocusGen, KeyEvent};

// The identity of a surface and the focus stamp belong to the platform
// interface, which reports them; the round function takes them as they are.
pub use kosmo_platform::{Stamp, SurfaceId};

/// Intra-surface region focus generation managed by the framework.
///
/// Advances monotonically whenever focus moves between regions inside a
/// surface and never wraps past `u64::MAX`.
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
}

impl Event {
    /// The surface targeted by this event.
    pub(crate) const fn surface(self) -> SurfaceId {
        match self {
            Event::Key { surface, .. }
            | Event::FocusIn { surface, .. }
            | Event::FocusOut { surface, .. }
            | Event::RegionFocusChanged { surface }
            | Event::SurfaceLost { surface, .. } => surface,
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

/// For each surface, the stamp of its latest focus in, whether it holds
/// focus, and its monotonic intra-surface [`RegionGen`].
#[derive(Debug, Default)]
pub(crate) struct FocusTable {
    surfaces: BTreeMap<SurfaceId, (Stamp, bool)>,
    regions: BTreeMap<SurfaceId, RegionGen>,
    active: Option<SurfaceId>,
}

impl FocusTable {
    /// The surface gained focus with `stamp`.
    pub(crate) fn enter(&mut self, surface: SurfaceId, stamp: Stamp) {
        self.surfaces.insert(surface, (stamp, true));
        self.regions.entry(surface).or_insert(RegionGen::INITIAL);
        self.active = Some(surface);
    }

    /// The surface lost the focus of `stamp`. A focus out with another
    /// stamp than the latest focus in is stale and changes nothing; the
    /// result says whether it applied.
    pub(crate) fn leave(&mut self, surface: SurfaceId, stamp: Stamp) -> bool {
        let applied = match self.surfaces.get_mut(&surface) {
            Some((current, holds)) if *current == stamp => {
                *holds = false;
                true
            }
            _ => false,
        };
        if applied && self.active == Some(surface) {
            self.active = self
                .surfaces
                .iter()
                .find_map(|(&id, &(_, holds))| holds.then_some(id));
        }
        applied
    }

    /// Records that `surface` was lost under a display server transition to
    /// `new_epoch`, clearing focus while updating the surface's known epoch so
    /// stale-epoch events are rejected with [`Dropped::Epoch`].
    pub(crate) fn surface_lost(&mut self, surface: SurfaceId, new_epoch: Epoch) {
        self.surfaces
            .insert(surface, (Stamp::new(new_epoch, FocusGen::new(0)), false));
        if self.active == Some(surface) {
            self.active = self
                .surfaces
                .iter()
                .find_map(|(&id, &(_, holds))| holds.then_some(id));
        }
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

    /// Advances `surface`'s [`RegionGen`] by 1, returning `None` without
    /// changing state if it has already reached `u64::MAX`.
    pub(crate) fn advance_region(&mut self, surface: SurfaceId) -> Option<RegionGen> {
        let current = self.region_gen(surface);
        let next = current.next()?;
        self.regions.insert(surface, next);
        Some(next)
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

        // Advancing RegionGen invalidates the previous RegionGen.
        let r1 = table.advance_region(s).unwrap();
        assert_eq!(r1, RegionGen::new(1));
        assert_eq!(
            table.check(s, st, RegionGen::INITIAL),
            Err(Dropped::RegionGeneration)
        );
        assert_eq!(table.check(s, st, r1), Ok(()));

        // FocusOut preserves monotonic RegionGen across re-entry.
        assert!(table.leave(s, st));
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
        table.enter(s, old_stamp);
        assert_eq!(table.check(s, old_stamp, RegionGen::INITIAL), Ok(()));

        table.surface_lost(s, Epoch::new(2));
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
}
