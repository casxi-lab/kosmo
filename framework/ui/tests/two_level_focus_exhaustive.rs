//! Bounded exhaustive exploration of two-level focus generations (window-level
//! `(Epoch, FocusGen)` combined with framework-level intra-surface `RegionGen`)
//! against an independent reference model.
//!
//! Scope:
//! - Two surfaces: main surface `s0` (with two regions `r0` and `r1`) and
//!   auxiliary surface `s1` (parent `s0`, with one region `r2`).
//! - Two ordinary keys: `k0` (`a`, HID `7:4`) and `k1` (`b`, HID `7:5`).
//! - Eighteen actions spanning window focus changes, stale focus-out, surface
//!   loss with epoch advancement (up to `MAX_EPOCH_BUMPS = 1`), auxiliary
//!   surface closure with parent focus return, intra-surface region switching
//!   and region destruction, current and stale key events across all three
//!   generation components, same-round region move with buffered tail key, and
//!   keys addressed to the non-active or closed surface.
//! - Breadth-first exploration up to `STEPS = 5` from two roots:
//!   - Root `A`: `epoch = 1`, `fg = 0`, `rg = 0`.
//!   - Root `B`: `epoch = 2`, `fg = u64::MAX - 2`, `rg = u64::MAX - 2`.
//!
//! Frozen transition vectors live in `tests/vectors/two_level_focus_exhaustive.tsv`
//! (hard cap `<= 2,000,000` bytes). To regenerate after an intentional protocol
//! change, run from the repository root:
//!
//! ```sh
//! cargo test --locked --manifest-path framework/Cargo.toml -p kosmo-ui --test two_level_focus_exhaustive -- --ignored write_vectors
//! ```
//!
//! Regular test runs recompute the full exploration in memory, assert every
//! invariant and model equivalence on every transition, assert the vector size
//! bound, and verify byte-for-byte equality with the committed vector file.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "exhaustive test harness uses deterministic fixtures and diagnostic assertions"
)]

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use kosmo_types::{
    Epoch, FocusGen, HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet, MonoTime, Size,
};
use kosmo_ui::{
    App, Binding, Command, Context, Control, EffectiveGen, Event, FOCUS_NAV_BINDINGS, FocusError,
    FocusManager, FocusNode, FocusTree, Handling, INSERT_TEXT, Input, JobPort, Key, Kind, Message,
    Node, Out, PageId, Phase, RegionGen, RegionId, Runtime, ScopeId, ScopeWrap, Stamp, SurfaceId,
    View, WidgetId,
};

/// Number of surfaces in scope (`s0` main, `s1` auxiliary with parent `s0`).
const SURFACES: usize = 2;
/// Number of ordinary keys in scope (`k0`, `k1`).
const KEYS: usize = 2;
/// Number of distinct actions explored at every reachable state.
const ACTIONS: usize = 18;
/// Maximum sequence length explored breadth-first from each root.
const STEPS: usize = 5;
/// Maximum display-server epoch advancements per path from a root.
const MAX_EPOCH_BUMPS: u8 = 1;
/// Hard byte-size ceiling for the committed vector file (2 MB).
const MAX_VECTOR_BYTES: usize = 2_000_000;
/// Exact reachable states per root (`A` and `B`).
const EXPECTED_STATES: [usize; 2] = [968, 715];
/// Exact transitions explored per root (`A` and `B`) across all states reached
/// in fewer than `STEPS = 5` steps (equivalent to all `2 * 18^5 = 3,779,136`
/// five-step action sequences from the two roots).
const EXPECTED_TRANSITIONS: [usize; 2] = [6_048, 5_418];

const S0: SurfaceId = SurfaceId::new(1);
const S1: SurfaceId = SurfaceId::new(2);
const PAGE: PageId = PageId::new(1);
const SCOPE: ScopeId = ScopeId::new(1);
const R0: RegionId = RegionId::new(1);
const R1: RegionId = RegionId::new(2);
const R2: RegionId = RegionId::new(3);

const K0: HidUsage = HidUsage::new(0x07, 0x04);
const K1: HidUsage = HidUsage::new(0x07, 0x05);
const KEY_USAGES: [HidUsage; KEYS] = [K0, K1];
const KEY_CHARS: [char; KEYS] = ['a', 'b'];

const VECTOR_PATH: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/vectors/two_level_focus_exhaustive.tsv"
);

/// Exploration root parameters.
#[derive(Clone, Copy, Debug)]
struct Root {
    name: &'static str,
    epoch: u64,
    fg: u64,
    rg: u64,
}

const ROOTS: [Root; 2] = [
    Root {
        name: "A",
        epoch: 1,
        fg: 0,
        rg: 0,
    },
    Root {
        name: "B",
        epoch: 2,
        fg: u64::MAX - 2,
        rg: u64::MAX - 2,
    },
];

/// The 18 actions of the bounded two-level focus interleaving scope.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Action {
    ServerFocusInS0,
    ServerFocusInS1,
    ServerFocusOutCurrent,
    ServerFocusOutStale,
    SurfaceLostS0,
    SurfaceClosedS1,
    RegionSwitchR0,
    RegionSwitchR1,
    RegionDestroyS0,
    KeyPressK0Current,
    KeyReleaseK0Current,
    KeyPressK1Current,
    KeyReleaseK1Current,
    KeyPressStaleEpoch,
    KeyPressStaleFocusGen,
    KeyPressStaleRegionGen,
    SameRoundMoveThenTailKey,
    KeyPressK0ToOtherSurface,
}

const ALL_ACTIONS: [Action; ACTIONS] = [
    Action::ServerFocusInS0,
    Action::ServerFocusInS1,
    Action::ServerFocusOutCurrent,
    Action::ServerFocusOutStale,
    Action::SurfaceLostS0,
    Action::SurfaceClosedS1,
    Action::RegionSwitchR0,
    Action::RegionSwitchR1,
    Action::RegionDestroyS0,
    Action::KeyPressK0Current,
    Action::KeyReleaseK0Current,
    Action::KeyPressK1Current,
    Action::KeyReleaseK1Current,
    Action::KeyPressStaleEpoch,
    Action::KeyPressStaleFocusGen,
    Action::KeyPressStaleRegionGen,
    Action::SameRoundMoveThenTailKey,
    Action::KeyPressK0ToOtherSurface,
];

impl Action {
    const fn token(self) -> &'static str {
        match self {
            Action::ServerFocusInS0 => "in:s0",
            Action::ServerFocusInS1 => "in:s1",
            Action::ServerFocusOutCurrent => "out:cur",
            Action::ServerFocusOutStale => "out:stale",
            Action::SurfaceLostS0 => "lost:s0",
            Action::SurfaceClosedS1 => "close:s1",
            Action::RegionSwitchR0 => "reg:r0",
            Action::RegionSwitchR1 => "reg:r1",
            Action::RegionDestroyS0 => "rdel:s0",
            Action::KeyPressK0Current => "kp:k0",
            Action::KeyReleaseK0Current => "kr:k0",
            Action::KeyPressK1Current => "kp:k1",
            Action::KeyReleaseK1Current => "kr:k1",
            Action::KeyPressStaleEpoch => "stale:ep",
            Action::KeyPressStaleFocusGen => "stale:fg",
            Action::KeyPressStaleRegionGen => "stale:rg",
            Action::SameRoundMoveThenTailKey => "tail:k1",
            Action::KeyPressK0ToOtherSurface => "other:k0",
        }
    }
}

/// Drop reason observed on a key event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DropKind {
    Epoch,
    Generation,
    RegionGeneration,
    NoFocus,
    Suppressed,
}

impl DropKind {
    const fn token(self) -> &'static str {
        match self {
            DropKind::Epoch => "ep",
            DropKind::Generation => "fg",
            DropKind::RegionGeneration => "rg",
            DropKind::NoFocus => "nf",
            DropKind::Suppressed => "sup",
        }
    }
}

/// Observable step outcome compared between the real `Runtime` SUT and the
/// independent reference `Model`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StepOutcome {
    /// No-op or refused transition (`sat` = generation saturation, `noop` = precondition unmet).
    Noop,
    RefusedSat,
    /// Focus or lifecycle transition accepted, reporting bitmask of synthetically released keys.
    Applied {
        released_mask: u8,
    },
    /// Key event delivered to `(surface_idx, region_idx)`.
    Delivered {
        surface: u8,
        region: u8,
    },
    /// Key event dropped with `reason`.
    Dropped(DropKind),
    /// Same-round region switch (`FOCUS_NEXT`) succeeded and buffered tail key dropped on `RegionGen`.
    MovedAndTailDropped {
        released_mask: u8,
    },
    /// Same-round `FOCUS_NEXT` refused at `RegionGen == u64::MAX`, so tail key saw unchanged `RegionGen` and delivered.
    SatAndTailDelivered {
        surface: u8,
        region: u8,
    },
}

impl StepOutcome {
    fn token(self) -> String {
        match self {
            StepOutcome::Noop => "-".to_string(),
            StepOutcome::RefusedSat => "rej:sat".to_string(),
            StepOutcome::Applied { released_mask: 0 } => "ok".to_string(),
            StepOutcome::Applied { released_mask } => {
                format!("ok:rel={}", mask_token(released_mask))
            }
            StepOutcome::Delivered { surface, region } => format!("del:s{surface}/r{region}"),
            StepOutcome::Dropped(kind) => format!("drop:{}", kind.token()),
            StepOutcome::MovedAndTailDropped { released_mask: 0 } => "move+drop:rg".to_string(),
            StepOutcome::MovedAndTailDropped { released_mask } => {
                format!("move:rel={}+drop:rg", mask_token(released_mask))
            }
            StepOutcome::SatAndTailDelivered { surface, region } => {
                format!("sat+del:s{surface}/r{region}")
            }
        }
    }
}

/// Canonical observable state key used for BFS deduplication and SUT == Model equality.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct ObsState {
    server_epoch: u64,
    server_fg: u64,
    epoch_bumps: u8,
    s0_entered: bool,
    s0_holds: bool,
    s0_epoch: u64,
    s0_fg: u64,
    s0_rg: u64,
    s0_r0_alive: bool,
    s0_r1_alive: bool,
    s0_active_region: u8, // 0 = r0, 1 = r1
    s0_held: u8,          // bit 0 = k0, bit 1 = k1
    s0_suppressed: u8,
    s1_alive: bool,
    s1_entered: bool,
    s1_holds: bool,
    s1_epoch: u64,
    s1_fg: u64,
    s1_rg: u64,
    s1_held: u8,
    s1_suppressed: u8,
}

impl ObsState {
    fn active_surface(&self) -> Option<u8> {
        if self.s0_holds {
            Some(0)
        } else if self.s1_holds {
            Some(1)
        } else {
            None
        }
    }

    fn token(&self) -> String {
        let holder = match self.active_surface() {
            Some(0) => format!("s0/r{}", self.s0_active_region),
            Some(1) => "s1/r2".to_string(),
            _ => "none".to_string(),
        };
        let (ep, fg, rg, held) = match self.active_surface() {
            Some(0) => (self.s0_epoch, self.s0_fg, self.s0_rg, self.s0_held),
            Some(1) => (self.s1_epoch, self.s1_fg, self.s1_rg, self.s1_held),
            _ => (self.server_epoch, self.server_fg, self.s0_rg, 0),
        };
        let flags = (u8::from(self.s0_r0_alive))
            | (u8::from(self.s0_r1_alive) << 1)
            | (u8::from(self.s1_alive) << 2);
        format!(
            "{holder}:{}/{}/{}:{}:{flags}",
            compact_gen(ep),
            compact_gen(fg),
            compact_gen(rg),
            mask_token(held),
        )
    }
}

fn compact_gen(value: u64) -> String {
    if value >= u64::MAX - 16 {
        let diff = u64::MAX - value;
        if diff == 0 {
            "M".to_string()
        } else {
            format!("M-{diff}")
        }
    } else {
        format!("{value}")
    }
}

fn mask_token(mask: u8) -> &'static str {
    match mask & 0b11 {
        0b00 => "-",
        0b01 => "k0",
        0b10 => "k1",
        _ => "k0+k1",
    }
}

fn usage_bit(usage: HidUsage) -> u8 {
    if usage == K0 {
        0b01
    } else if usage == K1 {
        0b10
    } else {
        0
    }
}

fn strict_usages_to_mask(usages: &[HidUsage], label: &str) -> u8 {
    let mut mask = 0_u8;
    for &u in usages {
        let bit = usage_bit(u);
        assert!(
            bit != 0,
            "unexpected untracked key usage {u:?} in {label} (all keys={usages:?})"
        );
        mask |= bit;
    }
    mask
}

// ============================================================================
// Independent reference model written strictly from the specification rules
// ============================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Model {
    root_epoch: u64,
    root_fg: u64,
    state: ObsState,
}

impl Model {
    fn root(root: Root) -> Model {
        Model {
            root_epoch: root.epoch,
            root_fg: root.fg,
            state: ObsState {
                server_epoch: root.epoch,
                server_fg: root.fg,
                epoch_bumps: 0,
                s0_entered: false,
                s0_holds: false,
                s0_epoch: root.epoch,
                s0_fg: root.fg,
                s0_rg: root.rg,
                s0_r0_alive: true,
                s0_r1_alive: true,
                s0_active_region: 0,
                s0_held: 0,
                s0_suppressed: 0,
                s1_alive: true,
                s1_entered: false,
                s1_holds: false,
                s1_epoch: root.epoch,
                s1_fg: root.fg,
                s1_rg: root.rg,
                s1_held: 0,
                s1_suppressed: 0,
            },
        }
    }

    fn clear_s0_held(&mut self) -> u8 {
        let rel = self.state.s0_held;
        self.state.s0_held = 0;
        self.state.s0_suppressed |= rel;
        rel
    }

    fn clear_s1_held(&mut self) -> u8 {
        let rel = self.state.s1_held;
        self.state.s1_held = 0;
        self.state.s1_suppressed |= rel;
        rel
    }

    fn step(&mut self, action: Action) -> StepOutcome {
        match action {
            Action::ServerFocusInS0 => {
                if self.state.s0_holds && self.state.s0_epoch == self.state.server_epoch {
                    return StepOutcome::Noop;
                }
                let Some(next_fg) = self.state.server_fg.checked_add(1) else {
                    return StepOutcome::RefusedSat;
                };
                self.state.server_fg = next_fg;
                let mut rel = 0;
                if self.state.s1_holds {
                    self.state.s1_holds = false;
                    rel |= self.clear_s1_held();
                }
                self.state.s0_entered = true;
                self.state.s0_holds = true;
                self.state.s0_epoch = self.state.server_epoch;
                self.state.s0_fg = next_fg;
                StepOutcome::Applied { released_mask: rel }
            }
            Action::ServerFocusInS1 => {
                if !self.state.s1_alive {
                    return StepOutcome::Noop;
                }
                if self.state.s1_holds && self.state.s1_epoch == self.state.server_epoch {
                    return StepOutcome::Noop;
                }
                let Some(next_fg) = self.state.server_fg.checked_add(1) else {
                    return StepOutcome::RefusedSat;
                };
                self.state.server_fg = next_fg;
                let mut rel = 0;
                if self.state.s0_holds {
                    self.state.s0_holds = false;
                    rel |= self.clear_s0_held();
                }
                self.state.s1_entered = true;
                self.state.s1_holds = true;
                self.state.s1_epoch = self.state.server_epoch;
                self.state.s1_fg = next_fg;
                StepOutcome::Applied { released_mask: rel }
            }
            Action::ServerFocusOutCurrent => match self.state.active_surface() {
                Some(0) => {
                    self.state.s0_holds = false;
                    let rel = self.clear_s0_held();
                    StepOutcome::Applied { released_mask: rel }
                }
                Some(1) => {
                    self.state.s1_holds = false;
                    let rel = self.clear_s1_held();
                    StepOutcome::Applied { released_mask: rel }
                }
                _ => StepOutcome::Noop,
            },
            Action::ServerFocusOutStale => StepOutcome::Noop,
            Action::SurfaceLostS0 => {
                if self.state.epoch_bumps >= MAX_EPOCH_BUMPS {
                    return StepOutcome::Noop;
                }
                let Some(next_epoch) = self.state.server_epoch.checked_add(1) else {
                    return StepOutcome::RefusedSat;
                };
                self.state.epoch_bumps += 1;
                self.state.server_epoch = next_epoch;
                let rel = self.clear_s0_held();
                self.state.s0_suppressed = 0;
                self.state.s0_entered = true;
                self.state.s0_holds = false;
                self.state.s0_epoch = next_epoch;
                self.state.s0_fg = 0;
                StepOutcome::Applied { released_mask: rel }
            }
            Action::SurfaceClosedS1 => {
                if !self.state.s1_alive {
                    return StepOutcome::Noop;
                }
                self.state.s1_alive = false;
                let mut rel = self.clear_s1_held();
                self.state.s1_suppressed = 0;
                let had_focus = self.state.s1_holds;
                self.state.s1_entered = false;
                self.state.s1_holds = false;
                self.state.s1_epoch = self.root_epoch;
                self.state.s1_fg = self.root_fg;
                if had_focus && self.state.s0_entered {
                    self.state.s0_holds = true;
                    if let Some(next_rg) = self.state.s0_rg.checked_add(1) {
                        self.state.s0_rg = next_rg;
                    }
                    rel |= self.clear_s0_held();
                }
                StepOutcome::Applied { released_mask: rel }
            }
            Action::RegionSwitchR0 => self.model_switch_region(0),
            Action::RegionSwitchR1 => self.model_switch_region(1),
            Action::RegionDestroyS0 => {
                if !(self.state.s0_r0_alive && self.state.s0_r1_alive) {
                    return StepOutcome::Noop;
                }
                let Some(next_rg) = self.state.s0_rg.checked_add(1) else {
                    return StepOutcome::RefusedSat;
                };
                if self.state.s0_active_region == 0 {
                    self.state.s0_r0_alive = false;
                    self.state.s0_active_region = 1;
                } else {
                    self.state.s0_r1_alive = false;
                    self.state.s0_active_region = 0;
                }
                self.state.s0_rg = next_rg;
                let rel = self.clear_s0_held();
                StepOutcome::Applied { released_mask: rel }
            }
            Action::KeyPressK0Current => self.model_key_current(0, true),
            Action::KeyReleaseK0Current => self.model_key_current(0, false),
            Action::KeyPressK1Current => self.model_key_current(1, true),
            Action::KeyReleaseK1Current => self.model_key_current(1, false),
            Action::KeyPressStaleEpoch => {
                let entered = match self.state.active_surface() {
                    Some(1) => self.state.s1_entered,
                    _ => self.state.s0_entered,
                };
                if entered {
                    StepOutcome::Dropped(DropKind::Epoch)
                } else {
                    StepOutcome::Dropped(DropKind::NoFocus)
                }
            }
            Action::KeyPressStaleFocusGen => {
                let entered = match self.state.active_surface() {
                    Some(1) => self.state.s1_entered,
                    _ => self.state.s0_entered,
                };
                if entered {
                    StepOutcome::Dropped(DropKind::Generation)
                } else {
                    StepOutcome::Dropped(DropKind::NoFocus)
                }
            }
            Action::KeyPressStaleRegionGen => {
                let entered = match self.state.active_surface() {
                    Some(1) => self.state.s1_entered,
                    _ => self.state.s0_entered,
                };
                if entered {
                    StepOutcome::Dropped(DropKind::RegionGeneration)
                } else {
                    StepOutcome::Dropped(DropKind::NoFocus)
                }
            }
            Action::SameRoundMoveThenTailKey => {
                if !self.state.s0_holds || !(self.state.s0_r0_alive && self.state.s0_r1_alive) {
                    return StepOutcome::Noop;
                }
                if let Some(next_rg) = self.state.s0_rg.checked_add(1) {
                    self.state.s0_active_region = 1 - self.state.s0_active_region;
                    self.state.s0_rg = next_rg;
                    let rel = self.clear_s0_held();
                    StepOutcome::MovedAndTailDropped { released_mask: rel }
                } else {
                    // FocusTable refuses RegionGen wrap at u64::MAX, so tail k1
                    // sees the unchanged current RegionGen and is delivered.
                    self.state.s0_suppressed &= !0b10;
                    self.state.s0_held |= 0b10;
                    StepOutcome::SatAndTailDelivered {
                        surface: 0,
                        region: self.state.s0_active_region,
                    }
                }
            }
            Action::KeyPressK0ToOtherSurface => StepOutcome::Dropped(DropKind::NoFocus),
        }
    }

    fn model_switch_region(&mut self, target: u8) -> StepOutcome {
        let target_alive = if target == 0 {
            self.state.s0_r0_alive
        } else {
            self.state.s0_r1_alive
        };
        if !self.state.s0_holds || !target_alive || self.state.s0_active_region == target {
            return StepOutcome::Noop;
        }
        let Some(next_rg) = self.state.s0_rg.checked_add(1) else {
            return StepOutcome::RefusedSat;
        };
        self.state.s0_active_region = target;
        self.state.s0_rg = next_rg;
        let rel = self.clear_s0_held();
        StepOutcome::Applied { released_mask: rel }
    }

    fn model_key_current(&mut self, key_idx: u8, is_press: bool) -> StepOutcome {
        let bit = 1_u8 << key_idx;
        match self.state.active_surface() {
            Some(0) => {
                if is_press {
                    self.state.s0_suppressed &= !bit;
                    self.state.s0_held |= bit;
                    StepOutcome::Delivered {
                        surface: 0,
                        region: self.state.s0_active_region,
                    }
                } else if (self.state.s0_suppressed & bit) != 0 {
                    self.state.s0_suppressed &= !bit;
                    StepOutcome::Dropped(DropKind::Suppressed)
                } else {
                    self.state.s0_held &= !bit;
                    StepOutcome::Delivered {
                        surface: 0,
                        region: self.state.s0_active_region,
                    }
                }
            }
            Some(1) => {
                if is_press {
                    self.state.s1_suppressed &= !bit;
                    self.state.s1_held |= bit;
                    StepOutcome::Delivered {
                        surface: 1,
                        region: 2,
                    }
                } else if (self.state.s1_suppressed & bit) != 0 {
                    self.state.s1_suppressed &= !bit;
                    StepOutcome::Dropped(DropKind::Suppressed)
                } else {
                    self.state.s1_held &= !bit;
                    StepOutcome::Delivered {
                        surface: 1,
                        region: 2,
                    }
                }
            }
            _ => StepOutcome::Dropped(DropKind::NoFocus),
        }
    }
}

// ============================================================================
// System Under Test: real `kosmo_ui::Runtime` with `FocusTree` + `FocusManager`
// ============================================================================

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

#[derive(Clone, Debug, PartialEq, Eq)]
struct ExControl {
    tag: u8,
}

#[derive(Default)]
struct ExApp {
    delivered: Vec<(u8, char)>,
}

impl Control<ExApp> for ExControl {
    type State = ();

    fn kind(&self) -> Kind {
        Kind::new("ex-ctrl")
    }

    fn bindings(&self) -> &'static [Binding] {
        if self.tag == 0 {
            FOCUS_NAV_BINDINGS
        } else {
            &[]
        }
    }

    fn handle(&self, phase: Phase, command: &Command, cx: &mut Context<'_, ExApp, ()>) -> Handling {
        if phase == Phase::Target
            && command.id == INSERT_TEXT
            && let Some(ch) = command.text
        {
            cx.message((self.tag, ch));
            return Handling::Handled;
        }
        Handling::Unhandled
    }

    fn layout(&self, _: &()) -> Node<'_> {
        Node::Fixed(Size::ZERO)
    }

    fn draw(&self, _: &mut kosmo_ui::DrawContext<'_, ()>) {}
}

impl App for ExApp {
    type Message = (u8, char);
    type Control = ExControl;
    type Port = NoJobs;

    fn update(&mut self, message: Message<Self>, _: &mut Out<Self>) {
        if let Message::Own(pair) = message {
            self.delivered.push(pair);
        }
    }

    fn view(&self) -> View<ExControl> {
        View::new(Key::new(0), ExControl { tag: 0 })
            .region()
            .child(View::new(Key::new(1), ExControl { tag: 1 }))
            .child(View::new(Key::new(2), ExControl { tag: 2 }))
            .child(View::new(Key::new(3), ExControl { tag: 3 }))
    }

    fn command(&self, _: &Command) -> Option<(u8, char)> {
        None
    }
}

fn make_key(meaning: KeyMeaning, mods_bits: u16, action: KeyAction, usage: HidUsage) -> KeyEvent {
    KeyEvent {
        meaning,
        mods: ModSet::from_bits(mods_bits),
        action,
        time: MonoTime::ZERO,
        usage,
        synthetic: false,
    }
}

struct Sut {
    root: Root,
    rt: Runtime<ExApp>,
    app: ExApp,
    w_root: WidgetId,
    w_r0: WidgetId,
    w_r1: WidgetId,
    server_epoch: u64,
    server_fg: u64,
    epoch_bumps: u8,
    s0_r0_alive: bool,
    s0_r1_alive: bool,
    s1_alive: bool,
    s0_last_stamp: Stamp,
    s1_last_stamp: Stamp,
    tick: u64,
}

impl Sut {
    fn new(root: Root) -> Sut {
        let mut rt = Runtime::new();
        let mut app = ExApp::default();
        // Build control tree once so WidgetIds are valid.
        rt.round(&mut app, Input::new(MonoTime::ZERO)).finish(&app);
        let ids = rt.tree().preorder();
        assert_eq!(ids.len(), 4);
        let (w_root, w_r0, w_r1, w_r2) = (ids[0], ids[1], ids[2], ids[3]);

        let init_stamp = Stamp::new(Epoch::new(root.epoch), FocusGen::new(root.fg));

        let mut tree0 = FocusTree::new();
        tree0
            .push(FocusNode::new(w_root, Key::new(0), None, PAGE, R0, SCOPE).with_focusable(false))
            .unwrap();
        tree0
            .push(FocusNode::new(
                w_r0,
                Key::new(1),
                Some(w_root),
                PAGE,
                R0,
                SCOPE,
            ))
            .unwrap();
        tree0
            .push(FocusNode::new(
                w_r1,
                Key::new(2),
                Some(w_root),
                PAGE,
                R1,
                SCOPE,
            ))
            .unwrap();
        let mut mgr0 = FocusManager::new(PAGE, SCOPE, init_stamp);
        mgr0.set_scope_wrap(SCOPE, ScopeWrap::Wrap);
        mgr0.request_focus(&tree0, w_root, w_r0).unwrap();
        rt.attach_focus_nav(S0, tree0, mgr0);
        rt.seed_region_gen(S0, RegionGen::new(root.rg));

        let mut tree1 = FocusTree::new();
        tree1
            .push(FocusNode::new(w_root, Key::new(0), None, PAGE, R2, SCOPE).with_focusable(false))
            .unwrap();
        tree1
            .push(FocusNode::new(
                w_r2,
                Key::new(3),
                Some(w_root),
                PAGE,
                R2,
                SCOPE,
            ))
            .unwrap();
        let mut mgr1 = FocusManager::new(PAGE, SCOPE, init_stamp);
        mgr1.set_scope_wrap(SCOPE, ScopeWrap::Wrap);
        mgr1.request_focus(&tree1, w_root, w_r2).unwrap();
        rt.attach_focus_nav(S1, tree1, mgr1);
        rt.seed_region_gen(S1, RegionGen::new(root.rg));
        rt.register_surface_parent(S1, S0);

        Sut {
            root,
            rt,
            app,
            w_root,
            w_r0,
            w_r1,
            server_epoch: root.epoch,
            server_fg: root.fg,
            epoch_bumps: 0,
            s0_r0_alive: true,
            s0_r1_alive: true,
            s1_alive: true,
            s0_last_stamp: init_stamp,
            s1_last_stamp: init_stamp,
            tick: 1,
        }
    }

    fn next_time(&mut self) -> MonoTime {
        let t = MonoTime::from_nanos(self.tick);
        self.tick += 1;
        t
    }

    fn s0_active_region(&self) -> u8 {
        match self.rt.focus_manager(S0).and_then(|m| m.active_region()) {
            Some(r) if r == R1 => 1,
            _ => 0,
        }
    }

    fn observe(&self) -> ObsState {
        let s0_info = self.rt.focus(S0);
        let s1_info = self.rt.focus(S1);
        let (s0_entered, s0_holds, s0_epoch, s0_fg) = match s0_info {
            Some((st, holds)) => (true, holds, st.epoch.get(), st.generation.get()),
            None => (false, false, self.root.epoch, self.root.fg),
        };
        let (s1_entered, s1_holds, s1_epoch, s1_fg) = match s1_info {
            Some((st, holds)) => (true, holds, st.epoch.get(), st.generation.get()),
            None => (false, false, self.root.epoch, self.root.fg),
        };
        ObsState {
            server_epoch: self.server_epoch,
            server_fg: self.server_fg,
            epoch_bumps: self.epoch_bumps,
            s0_entered,
            s0_holds,
            s0_epoch,
            s0_fg,
            s0_rg: self.rt.region_gen(S0).get(),
            s0_r0_alive: self.s0_r0_alive,
            s0_r1_alive: self.s0_r1_alive,
            s0_active_region: self.s0_active_region(),
            s0_held: strict_usages_to_mask(&self.rt.held_keys(S0), "s0 held"),
            s0_suppressed: strict_usages_to_mask(&self.rt.suppressed_keys(S0), "s0 suppressed"),
            s1_alive: self.s1_alive,
            s1_entered,
            s1_holds,
            s1_epoch,
            s1_fg,
            s1_rg: self.rt.region_gen(S1).get(),
            s1_held: strict_usages_to_mask(&self.rt.held_keys(S1), "s1 held"),
            s1_suppressed: strict_usages_to_mask(&self.rt.suppressed_keys(S1), "s1 suppressed"),
        }
    }

    fn parse_released_mask(lines: &[String]) -> u8 {
        let mut mask = 0_u8;
        for line in lines {
            if let Some(idx) = line.find("synthetic-release ") {
                let tail = &line[idx..];
                if tail.ends_with("usage 7:4") {
                    mask |= 0b01;
                } else if tail.ends_with("usage 7:5") {
                    mask |= 0b10;
                } else if tail.ends_with("usage 7:30") {
                    // Navigation trigger key Ctrl+] synthetically released on move.
                } else {
                    panic!("unexpected synthetic-release usage in record line: {line}");
                }
            }
        }
        mask
    }

    fn step(&mut self, action: Action) -> StepOutcome {
        self.app.delivered.clear();
        let before_counts = self.rt.counts();
        match action {
            Action::ServerFocusInS0 => {
                if let Some((st, true)) = self.rt.focus(S0)
                    && st.epoch.get() == self.server_epoch
                {
                    return StepOutcome::Noop;
                }
                let Some(next_fg) = self.server_fg.checked_add(1) else {
                    return StepOutcome::RefusedSat;
                };
                self.server_fg = next_fg;
                let stamp = Stamp::new(Epoch::new(self.server_epoch), FocusGen::new(next_fg));
                self.s0_last_stamp = stamp;
                let mut inp = Input::new(self.next_time());
                inp.events.push(Event::FocusIn { surface: S0, stamp });
                let out = self.rt.round(&mut self.app, inp).finish(&self.app);
                let rel = Self::parse_released_mask(out.record.lines());
                StepOutcome::Applied { released_mask: rel }
            }
            Action::ServerFocusInS1 => {
                if !self.s1_alive {
                    return StepOutcome::Noop;
                }
                if let Some((st, true)) = self.rt.focus(S1)
                    && st.epoch.get() == self.server_epoch
                {
                    return StepOutcome::Noop;
                }
                let Some(next_fg) = self.server_fg.checked_add(1) else {
                    return StepOutcome::RefusedSat;
                };
                self.server_fg = next_fg;
                let stamp = Stamp::new(Epoch::new(self.server_epoch), FocusGen::new(next_fg));
                self.s1_last_stamp = stamp;
                let mut inp = Input::new(self.next_time());
                inp.events.push(Event::FocusIn { surface: S1, stamp });
                let out = self.rt.round(&mut self.app, inp).finish(&self.app);
                let rel = Self::parse_released_mask(out.record.lines());
                StepOutcome::Applied { released_mask: rel }
            }
            Action::ServerFocusOutCurrent => {
                let target = if let Some((st, true)) = self.rt.focus(S0) {
                    Some((S0, st))
                } else if let Some((st, true)) = self.rt.focus(S1) {
                    Some((S1, st))
                } else {
                    None
                };
                let Some((surface, stamp)) = target else {
                    return StepOutcome::Noop;
                };
                let mut inp = Input::new(self.next_time());
                inp.events.push(Event::FocusOut { surface, stamp });
                let out = self.rt.round(&mut self.app, inp).finish(&self.app);
                let rel = Self::parse_released_mask(out.record.lines());
                StepOutcome::Applied { released_mask: rel }
            }
            Action::ServerFocusOutStale => {
                let (surface, cur_stamp) = if let Some((st, true)) = self.rt.focus(S0) {
                    (S0, st)
                } else if let Some((st, true)) = self.rt.focus(S1) {
                    (S1, st)
                } else {
                    (S0, self.s0_last_stamp)
                };
                let stale_fg = if cur_stamp.generation.get() > 0 {
                    cur_stamp.generation.get() - 1
                } else {
                    1
                };
                let mut inp = Input::new(self.next_time());
                inp.events.push(Event::FocusOut {
                    surface,
                    stamp: Stamp::new(cur_stamp.epoch, FocusGen::new(stale_fg)),
                });
                self.rt.round(&mut self.app, inp).finish(&self.app);
                StepOutcome::Noop
            }
            Action::SurfaceLostS0 => {
                if self.epoch_bumps >= MAX_EPOCH_BUMPS {
                    return StepOutcome::Noop;
                }
                let Some(next_epoch) = self.server_epoch.checked_add(1) else {
                    return StepOutcome::RefusedSat;
                };
                self.epoch_bumps += 1;
                self.server_epoch = next_epoch;
                self.s0_last_stamp = Stamp::new(Epoch::new(next_epoch), FocusGen::new(0));
                let mut inp = Input::new(self.next_time());
                inp.events.push(Event::SurfaceLost {
                    surface: S0,
                    new_epoch: Epoch::new(next_epoch),
                });
                let out = self.rt.round(&mut self.app, inp).finish(&self.app);
                let rel = Self::parse_released_mask(out.record.lines());
                StepOutcome::Applied { released_mask: rel }
            }
            Action::SurfaceClosedS1 => {
                if !self.s1_alive {
                    return StepOutcome::Noop;
                }
                self.s1_alive = false;
                let mut inp = Input::new(self.next_time());
                inp.events.push(Event::SurfaceClosed { surface: S1 });
                let out = self.rt.round(&mut self.app, inp).finish(&self.app);
                let rel = Self::parse_released_mask(out.record.lines());
                StepOutcome::Applied { released_mask: rel }
            }
            Action::RegionSwitchR0 => self.sut_switch_region(0),
            Action::RegionSwitchR1 => self.sut_switch_region(1),
            Action::RegionDestroyS0 => {
                if !(self.s0_r0_alive && self.s0_r1_alive) {
                    return StepOutcome::Noop;
                }
                let active_reg = self.s0_active_region();
                let victim = if active_reg == 0 {
                    self.w_r0
                } else {
                    self.w_r1
                };
                let held_before = strict_usages_to_mask(&self.rt.held_keys(S0), "s0 held");
                assert!(self.rt.focus_tree_mut(S0).unwrap().remove(victim));
                match self.rt.reconcile_focus(S0) {
                    Ok(Some(_)) => {
                        if active_reg == 0 {
                            self.s0_r0_alive = false;
                        } else {
                            self.s0_r1_alive = false;
                        }
                        // Drain queued synthetic-release lines so Runtime stays clean.
                        let t = self.next_time();
                        let out = self
                            .rt
                            .round(&mut self.app, Input::new(t))
                            .finish(&self.app);
                        let rel = Self::parse_released_mask(out.record.lines());
                        assert_eq!(rel, held_before);
                        StepOutcome::Applied { released_mask: rel }
                    }
                    Err(FocusError::GenerationExhausted) => {
                        // Roll back the tree removal because RegionGen is saturated at u64::MAX.
                        let mut rebuilt = FocusTree::new();
                        rebuilt
                            .push(
                                FocusNode::new(self.w_root, Key::new(0), None, PAGE, R0, SCOPE)
                                    .with_focusable(false),
                            )
                            .unwrap();
                        rebuilt
                            .push(FocusNode::new(
                                self.w_r0,
                                Key::new(1),
                                Some(self.w_root),
                                PAGE,
                                R0,
                                SCOPE,
                            ))
                            .unwrap();
                        rebuilt
                            .push(FocusNode::new(
                                self.w_r1,
                                Key::new(2),
                                Some(self.w_root),
                                PAGE,
                                R1,
                                SCOPE,
                            ))
                            .unwrap();
                        *self.rt.focus_tree_mut(S0).unwrap() = rebuilt;
                        StepOutcome::RefusedSat
                    }
                    other => panic!("unexpected reconcile_focus result: {other:?}"),
                }
            }
            Action::KeyPressK0Current => self.sut_key_current(0, KeyAction::Press, before_counts),
            Action::KeyReleaseK0Current => {
                self.sut_key_current(0, KeyAction::Release, before_counts)
            }
            Action::KeyPressK1Current => self.sut_key_current(1, KeyAction::Press, before_counts),
            Action::KeyReleaseK1Current => {
                self.sut_key_current(1, KeyAction::Release, before_counts)
            }
            Action::KeyPressStaleEpoch => {
                let (surface, cur_stamp) = self.active_or_s0_stamp();
                let stale_epoch = Epoch::new(cur_stamp.epoch.get().wrapping_sub(1));
                let mut inp = Input::new(self.next_time());
                inp.events.push(Event::Key {
                    surface,
                    stamp: Stamp::new(stale_epoch, cur_stamp.generation),
                    event: make_key(KeyMeaning::Char('a'), 0, KeyAction::Press, K0),
                });
                self.rt.round(&mut self.app, inp).finish(&self.app);
                self.classify_drop(before_counts)
            }
            Action::KeyPressStaleFocusGen => {
                let (surface, cur_stamp) = self.active_or_s0_stamp();
                let stale_fg = if cur_stamp.generation.get() > 0 {
                    cur_stamp.generation.get() - 1
                } else {
                    1
                };
                let mut inp = Input::new(self.next_time());
                inp.events.push(Event::Key {
                    surface,
                    stamp: Stamp::new(cur_stamp.epoch, FocusGen::new(stale_fg)),
                    event: make_key(KeyMeaning::Char('a'), 0, KeyAction::Press, K0),
                });
                self.rt.round(&mut self.app, inp).finish(&self.app);
                self.classify_drop(before_counts)
            }
            Action::KeyPressStaleRegionGen => {
                let (surface, cur_stamp) = self.active_or_s0_stamp();
                let cur_rg = self.rt.region_gen(surface).get();
                let stale_rg = if cur_rg > 0 { cur_rg - 1 } else { 1 };
                let passed = self.rt.check_effective_key(
                    surface,
                    EffectiveGen::from_stamp(cur_stamp, RegionGen::new(stale_rg)),
                );
                assert!(!passed, "stale RegionGen key must never pass");
                self.classify_drop(before_counts)
            }
            Action::SameRoundMoveThenTailKey => {
                let Some((stamp, true)) = self.rt.focus(S0) else {
                    return StepOutcome::Noop;
                };
                if !(self.s0_r0_alive && self.s0_r1_alive) {
                    return StepOutcome::Noop;
                }
                let rg_before = self.rt.region_gen(S0);
                let nav_usage = HidUsage::new(0x07, 0x30);
                let mut inp = Input::new(self.next_time());
                // Prior key triggers FOCUS_NEXT (Ctrl+]) advancing RegionGen on s0.
                inp.events.push(Event::Key {
                    surface: S0,
                    stamp,
                    event: make_key(KeyMeaning::Char(']'), 0x01, KeyAction::Press, nav_usage),
                });
                // Buffered tail key k1 Press in the same round carries round-entry RegionGen.
                inp.events.push(Event::Key {
                    surface: S0,
                    stamp,
                    event: make_key(KeyMeaning::Char('b'), 0, KeyAction::Press, K1),
                });
                let out = self.rt.round(&mut self.app, inp).finish(&self.app);
                let moved = self.rt.region_gen(S0) > rg_before;
                if moved {
                    assert_eq!(
                        self.rt.counts().dropped_region_generation,
                        before_counts.dropped_region_generation + 1
                    );
                    assert!(self.app.delivered.is_empty());
                    assert!(
                        self.rt.suppressed_keys(S0).contains(&nav_usage),
                        "moved region must suppress Ctrl+] trigger until physical release"
                    );
                } else {
                    assert_eq!(rg_before, RegionGen::new(u64::MAX));
                    assert_eq!(
                        self.rt.counts().dropped_region_generation,
                        before_counts.dropped_region_generation
                    );
                    assert_eq!(self.app.delivered.len(), 1);
                    assert!(
                        self.rt.held_keys(S0).contains(&nav_usage),
                        "saturated move must retain Ctrl+] in held_keys until physical release"
                    );
                }
                // Release the physical Ctrl+] navigation trigger key cleanly so
                // neither held_keys nor suppressed_keys retains an untracked key
                // (consumed as suppressed release when moved, or normal release
                // when RegionGen was saturated at u64::MAX).
                let mut rel_inp = Input::new(self.next_time());
                rel_inp.events.push(Event::Key {
                    surface: S0,
                    stamp,
                    event: make_key(KeyMeaning::Char(']'), 0x01, KeyAction::Release, nav_usage),
                });
                self.rt.round(&mut self.app, rel_inp).finish(&self.app);
                if moved {
                    let rel = Self::parse_released_mask(out.record.lines());
                    StepOutcome::MovedAndTailDropped { released_mask: rel }
                } else {
                    StepOutcome::SatAndTailDelivered {
                        surface: 0,
                        region: self.s0_active_region(),
                    }
                }
            }
            Action::KeyPressK0ToOtherSurface => {
                let (target_surface, stamp) = if self.rt.focus(S1).is_some_and(|(_, h)| h) {
                    let st = self.rt.focus(S0).map_or(self.s0_last_stamp, |(s, _)| s);
                    (S0, st)
                } else {
                    let st = self.rt.focus(S1).map_or(self.s1_last_stamp, |(s, _)| s);
                    (S1, st)
                };
                let mut inp = Input::new(self.next_time());
                inp.events.push(Event::Key {
                    surface: target_surface,
                    stamp,
                    event: make_key(KeyMeaning::Char('a'), 0, KeyAction::Press, K0),
                });
                self.rt.round(&mut self.app, inp).finish(&self.app);
                self.classify_drop(before_counts)
            }
        }
    }

    fn active_or_s0_stamp(&self) -> (SurfaceId, Stamp) {
        if let Some((st, true)) = self.rt.focus(S0) {
            (S0, st)
        } else if let Some((st, true)) = self.rt.focus(S1) {
            (S1, st)
        } else if let Some((st, _)) = self.rt.focus(S0) {
            (S0, st)
        } else {
            (S0, self.s0_last_stamp)
        }
    }

    fn sut_switch_region(&mut self, target: u8) -> StepOutcome {
        let s0_holds = self.rt.focus(S0).is_some_and(|(_, h)| h);
        let target_alive = if target == 0 {
            self.s0_r0_alive
        } else {
            self.s0_r1_alive
        };
        if !s0_holds || !target_alive || self.s0_active_region() == target {
            return StepOutcome::Noop;
        }
        let target_widget = if target == 0 { self.w_r0 } else { self.w_r1 };
        let held_before = strict_usages_to_mask(&self.rt.held_keys(S0), "s0 held");
        match self.rt.request_focus(S0, self.w_root, target_widget) {
            Ok(Some(_)) => {
                let t = self.next_time();
                let out = self
                    .rt
                    .round(&mut self.app, Input::new(t))
                    .finish(&self.app);
                let rel = Self::parse_released_mask(out.record.lines());
                assert_eq!(rel, held_before);
                StepOutcome::Applied { released_mask: rel }
            }
            Err(FocusError::GenerationExhausted) => StepOutcome::RefusedSat,
            other => panic!("unexpected request_focus result: {other:?}"),
        }
    }

    fn sut_key_current(
        &mut self,
        key_idx: usize,
        action: KeyAction,
        before_counts: kosmo_ui::Counts,
    ) -> StepOutcome {
        let (surface, stamp, surf_idx) = if let Some((st, true)) = self.rt.focus(S0) {
            (S0, st, 0_u8)
        } else if let Some((st, true)) = self.rt.focus(S1) {
            (S1, st, 1_u8)
        } else {
            (S0, self.s0_last_stamp, 2_u8)
        };
        let mut inp = Input::new(self.next_time());
        inp.events.push(Event::Key {
            surface,
            stamp,
            event: make_key(
                KeyMeaning::Char(KEY_CHARS[key_idx]),
                0,
                action,
                KEY_USAGES[key_idx],
            ),
        });
        let _ = self.rt.round(&mut self.app, inp).finish(&self.app);
        let counts = self.rt.counts();
        if counts.dropped_no_focus > before_counts.dropped_no_focus {
            return StepOutcome::Dropped(DropKind::NoFocus);
        }
        assert!(surf_idx < 2);
        if action == KeyAction::Press {
            assert_eq!(self.app.delivered.len(), 1);
            let delivered_region = self.app.delivered[0].0 - 1;
            StepOutcome::Delivered {
                surface: surf_idx,
                region: delivered_region,
            }
        } else {
            let suppressed =
                counts.dropped_region_generation > before_counts.dropped_region_generation;
            if suppressed {
                assert!(self.app.delivered.is_empty());
                StepOutcome::Dropped(DropKind::Suppressed)
            } else {
                let region = if surf_idx == 0 {
                    self.s0_active_region()
                } else {
                    2
                };
                StepOutcome::Delivered {
                    surface: surf_idx,
                    region,
                }
            }
        }
    }

    fn classify_drop(&self, before: kosmo_ui::Counts) -> StepOutcome {
        let after = self.rt.counts();
        assert!(
            self.app.delivered.is_empty(),
            "stale or unfocused key must never deliver"
        );
        if after.dropped_epoch > before.dropped_epoch {
            StepOutcome::Dropped(DropKind::Epoch)
        } else if after.dropped_generation > before.dropped_generation {
            StepOutcome::Dropped(DropKind::Generation)
        } else if after.dropped_region_generation > before.dropped_region_generation {
            StepOutcome::Dropped(DropKind::RegionGeneration)
        } else if after.dropped_no_focus > before.dropped_no_focus {
            StepOutcome::Dropped(DropKind::NoFocus)
        } else {
            panic!("expected drop counter increment: before={before:?} after={after:?}");
        }
    }
}

/// Checks global invariants on every transition.
fn check_invariants(
    before: ObsState,
    action: Action,
    outcome: StepOutcome,
    after: ObsState,
    sut: &Sut,
) -> Result<(), String> {
    // 1. Single-focus-holder invariant: never both surfaces focused.
    if after.s0_holds && after.s1_holds {
        return Err("both s0 and s1 hold focus simultaneously".to_string());
    }
    // 2. Zero stuck keys on any non-active surface or region (checked directly
    // against full Runtime::held_keys without filtering).
    if !after.s0_holds && (after.s0_held != 0 || !sut.rt.held_keys(S0).is_empty()) {
        return Err(format!(
            "non-active s0 has held keys {:?}",
            sut.rt.held_keys(S0)
        ));
    }
    if !after.s1_holds && (after.s1_held != 0 || !sut.rt.held_keys(S1).is_empty()) {
        return Err(format!(
            "non-active s1 has held keys {:?}",
            sut.rt.held_keys(S1)
        ));
    }
    if !after.s1_alive
        && (after.s1_holds
            || after.s1_entered
            || after.s1_held != 0
            || !sut.rt.held_keys(S1).is_empty()
            || !sut.rt.suppressed_keys(S1).is_empty())
    {
        return Err("closed auxiliary surface s1 retained focus or key state".to_string());
    }
    // 3. Monotonicity of generations (no wrap-around).
    if after.server_epoch < before.server_epoch {
        return Err("server_epoch regressed".to_string());
    }
    if after.server_fg < before.server_fg {
        return Err("server_fg regressed".to_string());
    }
    if after.s0_rg < before.s0_rg || after.s1_rg < before.s1_rg {
        return Err("RegionGen regressed".to_string());
    }
    // 4. FocusTable and FocusManager RegionGen must stay strictly synchronized.
    if sut.rt.region_gen(S0) != sut.rt.focus_manager(S0).unwrap().region_gen() {
        return Err("s0 FocusTable and FocusManager RegionGen diverged".to_string());
    }
    // 5. Active region on s0 must always be alive.
    let active_r_alive = if after.s0_active_region == 0 {
        after.s0_r0_alive
    } else {
        after.s0_r1_alive
    };
    if !active_r_alive {
        return Err("s0 active region is destroyed".to_string());
    }
    // 6. Stale-key and other-surface actions must never deliver or mutate held keys.
    if matches!(
        action,
        Action::KeyPressStaleEpoch
            | Action::KeyPressStaleFocusGen
            | Action::KeyPressStaleRegionGen
            | Action::KeyPressK0ToOtherSurface
    ) {
        if !matches!(outcome, StepOutcome::Dropped(_)) {
            return Err(format!("stale/other key was not dropped: {outcome:?}"));
        }
        if after != before {
            return Err("stale/other key mutated state".to_string());
        }
    }
    // 7. Key delivery can target only the currently focused surface and active region.
    if let StepOutcome::Delivered { surface, region } = outcome {
        match after.active_surface() {
            Some(0) if surface == 0 && region == after.s0_active_region => {}
            Some(1) if surface == 1 && region == 2 => {}
            other => {
                return Err(format!(
                    "key delivered to s{surface}/r{region} while active is {other:?}"
                ));
            }
        }
    }
    Ok(())
}

struct Transition {
    from: usize,
    action: Action,
    outcome: StepOutcome,
    to: usize,
    observed: ObsState,
}

struct Exploration {
    root: Root,
    states: Vec<ObsState>,
    transitions: Vec<Transition>,
}

fn replay_sut(root: Root, path: &[Action]) -> Sut {
    let mut sut = Sut::new(root);
    for &act in path {
        let _ = sut.step(act);
    }
    sut
}

fn explore(root: Root) -> Exploration {
    assert_eq!(SURFACES, 2);
    assert_eq!(KEYS, 2);
    assert_eq!(ALL_ACTIONS.len(), ACTIONS);

    let init_sut = Sut::new(root);
    let init_obs = init_sut.observe();
    let init_model = Model::root(root);
    assert_eq!(init_obs, init_model.state);

    let mut known: BTreeMap<ObsState, usize> = BTreeMap::from([(init_obs, 0)]);
    let mut states: Vec<ObsState> = vec![init_obs];
    let mut paths: Vec<Vec<Action>> = vec![Vec::new()];
    let mut transitions: Vec<Transition> = Vec::new();

    let mut layer = vec![0_usize];
    for _depth in 0..STEPS {
        let mut next_layer = Vec::new();
        for from in layer {
            let from_state = states[from];
            let from_path = paths[from].clone();
            for &action in &ALL_ACTIONS {
                let mut sut = replay_sut(root, &from_path);
                let sut_outcome = sut.step(action);
                let sut_after = sut.observe();

                let mut model = Model {
                    root_epoch: root.epoch,
                    root_fg: root.fg,
                    state: from_state,
                };
                let model_outcome = model.step(action);
                let model_after = model.state;

                if sut_outcome != model_outcome || sut_after != model_after {
                    let mut trace: Vec<&str> = from_path.iter().map(|a| a.token()).collect();
                    trace.push(action.token());
                    panic!(
                        "root {} path [{}]: SUT ({sut_outcome:?}, {sut_after:?}) != Model ({model_outcome:?}, {model_after:?})",
                        root.name,
                        trace.join(" ")
                    );
                }
                if let Err(err) = check_invariants(from_state, action, sut_outcome, sut_after, &sut)
                {
                    let mut trace: Vec<&str> = from_path.iter().map(|a| a.token()).collect();
                    trace.push(action.token());
                    panic!("root {} path [{}]: {err}", root.name, trace.join(" "));
                }

                let to = match known.get(&sut_after) {
                    Some(&idx) => idx,
                    None => {
                        let idx = states.len();
                        known.insert(sut_after, idx);
                        states.push(sut_after);
                        let mut p = from_path.clone();
                        p.push(action);
                        paths.push(p);
                        next_layer.push(idx);
                        idx
                    }
                };
                transitions.push(Transition {
                    from,
                    action,
                    outcome: sut_outcome,
                    to,
                    observed: sut_after,
                });
            }
        }
        layer = next_layer;
    }

    Exploration {
        root,
        states,
        transitions,
    }
}

fn render_vectors(explorations: &[Exploration]) -> String {
    let mut out = String::new();
    out.push_str("id\troot\tfrom\taction\toutcome\tto\tobserved\n");
    let mut id = 1_usize;
    for exp in explorations {
        for tr in &exp.transitions {
            let _ = writeln!(
                out,
                "{id}\t{}\t{}\t{}\t{}\t{}\t{}",
                exp.root.name,
                tr.from,
                tr.action.token(),
                tr.outcome.token(),
                tr.to,
                tr.observed.token(),
            );
            id += 1;
        }
    }
    out
}

fn run_all() -> (Vec<Exploration>, String) {
    let explorations: Vec<Exploration> = ROOTS.iter().copied().map(explore).collect();
    let tsv = render_vectors(&explorations);
    assert!(
        tsv.len() <= MAX_VECTOR_BYTES,
        "frozen vector file {} bytes exceeds ceiling {MAX_VECTOR_BYTES} bytes",
        tsv.len()
    );
    (explorations, tsv)
}

#[test]
#[ignore = "regenerates committed exhaustive vector file"]
fn write_vectors() {
    let (explorations, tsv) = run_all();
    let path = Path::new(VECTOR_PATH);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, tsv.as_bytes()).unwrap();
    let total_states: usize = explorations.iter().map(|e| e.states.len()).sum();
    let total_transitions: usize = explorations.iter().map(|e| e.transitions.len()).sum();
    eprintln!(
        "wrote {} bytes (states: A={}, B={}, total={}; transitions: A={}, B={}, total={})",
        tsv.len(),
        explorations[0].states.len(),
        explorations[1].states.len(),
        total_states,
        explorations[0].transitions.len(),
        explorations[1].transitions.len(),
        total_transitions,
    );
}

#[test]
fn two_level_focus_exhaustive_matches_model_and_frozen_vectors() {
    let (explorations, tsv) = run_all();
    assert_eq!(explorations[0].states.len(), EXPECTED_STATES[0]);
    assert_eq!(explorations[1].states.len(), EXPECTED_STATES[1]);
    assert_eq!(explorations[0].transitions.len(), EXPECTED_TRANSITIONS[0]);
    assert_eq!(explorations[1].transitions.len(), EXPECTED_TRANSITIONS[1]);
    assert!(tsv.len() <= MAX_VECTOR_BYTES);

    let on_disk = fs::read_to_string(VECTOR_PATH).unwrap_or_else(|err| {
        panic!(
            "missing frozen vector file {VECTOR_PATH} ({err}); regenerate with:\n\
             cargo test --locked --manifest-path framework/Cargo.toml -p kosmo-ui --test two_level_focus_exhaustive -- --ignored write_vectors"
        )
    });
    assert_eq!(
        tsv.as_bytes(),
        on_disk.as_bytes(),
        "recomputed exhaustive vectors differ from {VECTOR_PATH}"
    );
}
