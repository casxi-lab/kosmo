//! The conformance suite of the platform interface: 26 numbered
//! requirements (16 base requirements and 10 extended requirements) that
//! backends keep, checked through [`PlatformTestHooks`].
//!
//! Each requirement is checked on a new backend, which the caller builds
//! from the suite's [`Setup`]: the capabilities and the resource table
//! that the requirements expect. [`check`] checks one requirement and
//! [`run`] all of them, in order. The requirements that concern a bound
//! check it exactly at the bound and one over it. Before injecting
//! events, a requirement takes the events that the backend queued itself,
//! such as those of a new surface, by waiting until a wait returns none.
//!
//! The requirements, numbered as [`TITLES`] lists them:
//!
//! 1. A wait returns injected events in the order they were injected, each
//!    once and as injected, whatever their focus stamps.
//! 2. A wait that returns no event ends with `Deadline` when its deadline
//!    is not later than the clock, and otherwise, or without a deadline,
//!    with `Idle`, without blocking.
//! 3. A wait returns at most `MAX_EVENTS_PER_WAIT` events; later events
//!    stay queued in order for the next wait.
//! 4. The clock reads 0 on a new backend and then the time that the driver
//!    advanced it to; waits and other port calls do not change it, and
//!    advancing to an earlier time returns `InvalidArgument` and changes
//!    nothing.
//! 5. The identities of surfaces are distinct, and the identity of a
//!    destroyed surface is stale: `destroy_surface`, `buffer`, `present` and
//!    `update` on it return `StaleHandle` and change nothing.
//! 6. At most `MAX_SURFACES` surfaces exist at once; creating one more
//!    returns `Exhausted`, and the others keep working.
//! 7. Two surfaces keep their presentations and read-backs, their
//!    accessibility trees and their events apart.
//! 8. A buffer is described with its surface's size and format, and after
//!    a presentation `read_back` returns that description and the presented
//!    bytes, byte for byte, also after a later presentation.
//! 9. After a presentation, `buffer` returns `Busy` until a wait returns
//!    the surface's `Released`; then it hands out the buffer again.
//! 10. A presentation has at most `MAX_RECTS_PER_PRESENT` rectangles; one
//!     with more returns `Exhausted`, presents nothing and leaves the
//!     read-back as it was.
//! 11. Every reading of `caps` is the same and holds the formats and the
//!     output size that the backend was built with; a surface in another
//!     format is `Unsupported` and is not created.
//! 12. `resource` returns the bytes of the backend's table; an identity
//!     outside the table and a missing resource injected with
//!     `inject_fault` return `NotFound`, and later calls work as before.
//! 13. Tree updates apply in order to the tree that the backend keeps for
//!     a surface, which `a11y_tree` returns; a first update without the
//!     whole tree returns `InvalidArgument` and creates no tree.
//! 14. The tree of a surface has at most `MAX_A11Y_NODES` nodes; an update
//!     that would pass the bound returns `Exhausted` and leaves the tree as
//!     it was.
//! 15. At most `MAX_INJECTED` injected events wait to be returned; one more
//!     returns `Exhausted`, the waits return exactly the injected ones, and
//!     once they are returned, injecting works again.
//! 16. A disconnection injected with `inject_fault` ends the next wait with
//!     `Disconnected`, and `shutdown` then returns `Ok` without panicking.
//! 17. `request_frame` checks for a live surface, coalesces duplicate pending
//!     requests on a surface, and delivers `Frame` events with monotonically
//!     non-decreasing `FrameHint.target_time`.
//! 18. `present` assigns strictly increasing `commit_seq` values and delivers
//!     `PresentationFeedback` (`Presented` and injected `Discarded`).
//! 19. `set_clipboard` and `get_clipboard` seal immutable snapshots, negotiate
//!     exact media types, reject invalid types or stale surfaces, and leave
//!     stored snapshots unchanged on error.
//! 20. `ClipboardPort` enforces `MAX_CLIPBOARD_BYTES`, `MAX_CLIPBOARD_TYPES`
//!     and `MAX_CLIPBOARD_TYPE_LEN` (`Exhausted` on overflow without mutating
//!     state) and gates access to the focused surface.
//! 21. `create_surface` supports `Popup`, `Dialog` and `Overlay`, validates
//!     parent liveness, rejects `Dialog` whose parent or ancestor chain
//!     contains an `Overlay`, validates anchor bounds, and enforces
//!     `MAX_SURFACES`. The platform interface exposes no z-order query;
//!     dialog-over-parent stacking is enforced by the scene tree and display
//!     server.
//! 22. `SurfaceClosed` is delivered for auxiliary surfaces in order, and
//!     `destroy_surface` drops backend-queued `SurfaceClosed` events while
//!     preserving driver-injected events.
//! 23. Focus stamps (`Epoch` and `FocusGen`) on `Key`, `FocusIn` and
//!     `FocusOut` are preserved verbatim across multiple surfaces.
//! 24. `SurfaceLost` carries `new_epoch`, allows clean destroy/recreate with
//!     stale old handle, and preserves old and new epochs verbatim on
//!     subsequent key events.
//! 25. `CapsChanged` updates `caps()` upon delivery in `wait`, and later
//!     `create_surface` calls validate formats against the updated caps.
//! 26. `FaultPort::RequestFrame`, `SetClipboard` and `GetClipboard` support
//!     single-shot fault injection, return `Busy` when already armed, leave
//!     state unchanged on trigger, and recover on the next call.

use std::collections::BTreeMap;
use std::fmt;

use kosmo_platform::accesskit::{Node, NodeId, Role, TreeId, TreeInfo, TreeUpdate};
use kosmo_platform::{
    AccessibilityTree, ClipboardData, ClipboardSnapshot, FaultPort, MAX_A11Y_NODES,
    MAX_CLIPBOARD_BYTES, MAX_CLIPBOARD_TYPE_LEN, MAX_CLIPBOARD_TYPES, MAX_EVENTS_PER_WAIT,
    MAX_INJECTED, MAX_RECTS_PER_PRESENT, MAX_SURFACES, PixelSize, PlatformCaps, PlatformError,
    PlatformEvent, PlatformTestHooks, PresentationOutcome, ResourceId, Stamp, SurfaceId,
    SurfaceRequest, SurfaceRole, WaitEnd,
};
use kosmo_types::{
    BufferDesc, DamageRect, Epoch, FocusGen, HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet,
    MonoTime, PixelFormat,
};

/// The number of base requirements (1 through 16).
pub const BASE_REQUIREMENTS: usize = 16;

/// The total number of requirements (1 through 26).
pub const REQUIREMENTS: usize = 26;

/// The title of each requirement: requirement `n` is `TITLES[n - 1]`.
pub const TITLES: [&str; REQUIREMENTS] = [
    "a wait returns injected events in order, each once and as injected",
    "a wait without events ends at its deadline or is idle, without blocking",
    "a wait returns at most MAX_EVENTS_PER_WAIT events and keeps the rest in order",
    "the clock reads what the driver advanced it to, and only that",
    "surface identities are distinct, and a destroyed one is stale",
    "at most MAX_SURFACES surfaces exist at once",
    "two surfaces keep their presentations, trees and events apart",
    "a buffer has its surface's size and format and reads back as presented",
    "a presented buffer is busy until a wait returns its release",
    "a presentation has at most MAX_RECTS_PER_PRESENT rectangles",
    "the capabilities stay the same, and other formats are unsupported",
    "resources come from the backend's table, or are not found",
    "tree updates apply in order to a tree whose first update is whole",
    "the tree of a surface has at most MAX_A11Y_NODES nodes",
    "at most MAX_INJECTED injected events wait to be returned",
    "an injected disconnection ends the next wait, and shutdown still succeeds",
    "request_frame checks liveness, coalesces duplicates and reports monotonic hints",
    "present delivers strictly increasing commit_seq presentation feedback",
    "clipboard seals immutable snapshots, negotiates types and rejects invalid inputs",
    "clipboard enforces byte and type bounds and gates access to the focused surface",
    "surface roles validate parent liveness, anchor bounds and MAX_SURFACES",
    "SurfaceClosed delivers in order and destroy_surface drops backend-queued closes",
    "multi-surface input and focus events preserve their focus stamps verbatim",
    "SurfaceLost carries new_epoch, allows clean rebuild and preserves event epochs",
    "CapsChanged updates caps on delivery and governs subsequent create_surface calls",
    "extended fault ports fail once without mutating state and recover",
];

/// What the caller builds each backend under test with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Setup {
    /// The capabilities: [`Setup::FORMATS`] on an output of 64 by 48
    /// pixels.
    pub caps: PlatformCaps,
    /// The resources: two resources with bytes of their own.
    pub resources: BTreeMap<ResourceId, Vec<u8>>,
}

impl Setup {
    /// The accepted pixel formats, the preferred first. A surface in
    /// [`PixelFormat::Rgb565`] is unsupported.
    pub const FORMATS: [PixelFormat; 2] = [PixelFormat::Rgba8Premul, PixelFormat::Xrgb8888];
}

/// A requirement that a backend does not keep, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    /// The number of the requirement.
    pub requirement: usize,
    /// What the check observed.
    pub reason: String,
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let title = title(self.requirement).unwrap_or("no such requirement");
        write!(
            f,
            "requirement {} ({title}) fails: {}",
            self.requirement, self.reason
        )
    }
}

/// The result of every checked requirement, in order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    results: Vec<(usize, Result<(), Failure>)>,
}

impl Report {
    /// The result of requirement `n`, if it was checked.
    pub fn result(&self, n: usize) -> Option<&Result<(), Failure>> {
        self.results
            .iter()
            .find_map(|(req, result)| (*req == n).then_some(result))
    }

    /// The numbers of the requirements that failed, in order.
    pub fn failing(&self) -> Vec<usize> {
        self.results
            .iter()
            .filter_map(|(_, result)| result.as_ref().err().map(|failure| failure.requirement))
            .collect()
    }
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (req, result) in &self.results {
            match result {
                Ok(()) => writeln!(
                    f,
                    "requirement {req} ({}) holds",
                    title(*req).unwrap_or_default()
                )?,
                Err(failure) => writeln!(f, "{failure}")?,
            }
        }
        Ok(())
    }
}

/// The title of requirement `n`, if there is one.
pub fn title(n: usize) -> Option<&'static str> {
    TITLES.get(n.checked_sub(1)?).copied()
}

/// Feature capabilities of a backend under conformance testing.
///
/// Backends implementing the full platform interface use
/// [`BackendSupport::FULL`] (the default for [`check`] and [`run`]). Backends
/// that intentionally return [`PlatformError::Unsupported`] for staged
/// extensions declare those capabilities explicitly with [`check_with_support`]
/// and [`run_subset_with_support`], so full backends cannot silently pass
/// checks by returning `Unsupported`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BackendSupport {
    /// Whether `create_surface` accepts [`SurfaceRole::Overlay`].
    pub overlay_role: bool,
    /// Whether `request_frame` is implemented rather than returning
    /// [`PlatformError::Unsupported`].
    pub request_frame: bool,
    /// Whether `set_clipboard` and `get_clipboard` are implemented rather than
    /// returning [`PlatformError::Unsupported`].
    pub clipboard: bool,
}

impl BackendSupport {
    /// Full platform support; every capability is required to succeed.
    pub const FULL: Self = Self {
        overlay_role: true,
        request_frame: true,
        clipboard: true,
    };
}

/// Checks requirement `n` on a backend that `new` builds from the suite's
/// setup, requiring [`BackendSupport::FULL`].
pub fn check<P: PlatformTestHooks>(n: usize, new: impl FnOnce(&Setup) -> P) -> Result<(), Failure> {
    check_with_support(n, BackendSupport::FULL, new)
}

/// Checks requirement `n` on a backend that `new` builds from the suite's
/// setup, using `support` to govern staged capabilities.
pub fn check_with_support<P: PlatformTestHooks>(
    n: usize,
    support: BackendSupport,
    new: impl FnOnce(&Setup) -> P,
) -> Result<(), Failure> {
    let fail = |reason| Failure {
        requirement: n,
        reason,
    };
    let setup = setup().map_err(fail)?;
    let mut platform = new(&setup);
    let p = &mut platform;
    let outcome = match n {
        1 => injected_events_come_back_in_order(p),
        2 => a_wait_without_events_ends_at_its_deadline_or_is_idle(p),
        3 => a_wait_returns_at_most_the_bound_of_events(p),
        4 => the_clock_reads_what_the_driver_advanced_it_to(p),
        5 => surfaces_are_distinct_and_destroyed_ones_stale(p),
        6 => at_most_the_bound_of_surfaces_exist(p),
        7 => two_surfaces_stay_apart(p),
        8 => a_buffer_reads_back_as_presented(p),
        9 => a_presented_buffer_is_busy_until_released(p),
        10 => a_presentation_has_at_most_the_bound_of_rectangles(p),
        11 => the_capabilities_stay_and_other_formats_are_unsupported(p, &setup),
        12 => resources_come_from_the_table(p, &setup),
        13 => tree_updates_apply_in_order(p),
        14 => a_tree_has_at_most_the_bound_of_nodes(p),
        15 => at_most_the_bound_of_injected_events_wait(p),
        16 => an_injected_disconnection_ends_the_next_wait(p),
        17 => frame_request_validates_coalesces_and_is_monotonic(p),
        18 => presentation_feedback_assigns_monotonic_seq_and_delivers_outcomes(p),
        19 => clipboard_seals_snapshot_and_negotiates_types(p),
        20 => clipboard_enforces_bounds_and_focus_gating(p),
        21 => surface_roles_validate_parent_anchor_and_bound(p),
        22 => surface_closed_delivers_and_drops_backend_queued_on_destroy(p),
        23 => multi_surface_preserves_focus_stamps(p, support),
        24 => surface_lost_allows_clean_rebuild_and_preserves_epochs(p),
        25 => caps_changed_updates_caps_and_surface_validation(p, &setup),
        26 => new_fault_ports_fail_once_and_recover(p, support),
        _ => Err("no such requirement".to_string()),
    };
    outcome.map_err(fail)
}

/// Checks every requirement in order, each on a new backend that `new`
/// builds from the suite's setup.
pub fn run<P: PlatformTestHooks>(mut new: impl FnMut(&Setup) -> P) -> Report {
    Report {
        results: (1..=REQUIREMENTS)
            .map(|n| (n, check(n, &mut new)))
            .collect(),
    }
}

/// Checks the listed requirements in order, each on a new backend that `new`
/// builds from the suite's setup, requiring [`BackendSupport::FULL`].
pub fn run_subset<P: PlatformTestHooks>(
    requirements: &[usize],
    new: impl FnMut(&Setup) -> P,
) -> Report {
    run_subset_with_support(requirements, BackendSupport::FULL, new)
}

/// Checks the listed requirements in order, each on a new backend that `new`
/// builds from the suite's setup, using `support` to govern staged capabilities.
pub fn run_subset_with_support<P: PlatformTestHooks>(
    requirements: &[usize],
    support: BackendSupport,
    mut new: impl FnMut(&Setup) -> P,
) -> Report {
    Report {
        results: requirements
            .iter()
            .map(|&n| (n, check_with_support(n, support, &mut new)))
            .collect(),
    }
}

/// What a check observed when it fails.
type Outcome = Result<(), String>;

/// The size of the surfaces that the checks create.
const SURFACE: (u32, u32) = (16, 12);

/// The most waits that a check makes to take the events of a backend.
const WAITS: usize = MAX_INJECTED + 16;

const FIRST: ResourceId = ResourceId::new("conformance-first.bin");
const SECOND: ResourceId = ResourceId::new("conformance-second.bin");
const MISSING: ResourceId = ResourceId::new("conformance-missing.bin");

fn setup() -> Result<Setup, String> {
    let output = PixelSize::new(64, 48).ok_or("the output size is not valid")?;
    Ok(Setup {
        caps: PlatformCaps::new(Setup::FORMATS.to_vec(), output),
        resources: BTreeMap::from([(FIRST, b"first".to_vec()), (SECOND, vec![0, 1, 254, 255])]),
    })
}

fn ensure(holds: bool, why: impl FnOnce() -> String) -> Outcome {
    if holds { Ok(()) } else { Err(why()) }
}

fn same<T: PartialEq + fmt::Debug>(what: &str, got: T, want: T) -> Outcome {
    ensure(got == want, || {
        format!("{what}: got {got:?}, want {want:?}")
    })
}

fn call<T>(what: &str, result: Result<T, PlatformError>) -> Result<T, String> {
    result.map_err(|error| format!("{what} failed with {error:?}"))
}

fn wait<P: PlatformTestHooks>(
    p: &mut P,
    deadline: Option<MonoTime>,
) -> Result<(WaitEnd, Vec<PlatformEvent>), String> {
    let mut events = Vec::new();
    let end = call("wait", p.wait(deadline, &mut events))?;
    Ok((end, events))
}

/// Takes events until a wait returns none, and returns them.
fn settle<P: PlatformTestHooks>(p: &mut P) -> Result<Vec<PlatformEvent>, String> {
    let mut taken = Vec::new();
    for _ in 0..WAITS {
        let (_, events) = wait(p, None)?;
        if events.is_empty() {
            return Ok(taken);
        }
        taken.extend(events);
    }
    Err(format!("{WAITS} waits kept returning events"))
}

fn request(format: PixelFormat) -> Result<SurfaceRequest, String> {
    let size = PixelSize::new(SURFACE.0, SURFACE.1).ok_or("the surface size is not valid")?;
    Ok(SurfaceRequest {
        role: SurfaceRole::Main,
        size,
        format,
    })
}

fn create<P: PlatformTestHooks>(p: &mut P, format: PixelFormat) -> Result<SurfaceId, String> {
    call("create_surface", p.create_surface(request(format)?))
}

/// A new surface in the preferred format, with the events of its creation
/// taken.
fn settled_surface<P: PlatformTestHooks>(p: &mut P) -> Result<SurfaceId, String> {
    let surface = create(p, Setup::FORMATS[0])?;
    settle(p)?;
    Ok(surface)
}

fn whole() -> Result<DamageRect, String> {
    DamageRect::new(0, 0, SURFACE.0, SURFACE.1).ok_or_else(|| "no whole rectangle".to_string())
}

/// Fills the surface's buffer with a pattern of `seed`, presents it with
/// `damage` and returns the description and the bytes.
fn draw_and_present<P: PlatformTestHooks>(
    p: &mut P,
    s: SurfaceId,
    seed: u8,
    damage: &[DamageRect],
) -> Result<(BufferDesc, Vec<u8>), String> {
    let buffer = call("buffer", p.buffer(s))?;
    for (index, byte) in buffer.bytes.iter_mut().enumerate() {
        *byte = (index as u8).wrapping_mul(31).wrapping_add(seed);
    }
    let drawn = (buffer.desc, buffer.bytes.to_vec());
    call("present", p.present(s, damage))?;
    Ok(drawn)
}

/// Waits until a wait returns the release of the surface's buffer.
fn release<P: PlatformTestHooks>(p: &mut P, s: SurfaceId) -> Outcome {
    for _ in 0..WAITS {
        let (_, events) = wait(p, None)?;
        if events.contains(&PlatformEvent::Released { surface: s }) {
            return Ok(());
        }
    }
    Err(format!("no wait returned the release of {s:?}"))
}

/// What a surface presented: the description, the bytes and the update
/// rectangles.
type Presented = (BufferDesc, Vec<u8>, Vec<DamageRect>);

/// The surface's read-back as owned values.
fn read_back<P: PlatformTestHooks>(p: &P, s: SurfaceId) -> Result<Option<Presented>, String> {
    let read = call("read_back", p.read_back(s))?;
    Ok(read.map(|read| (read.desc, read.bytes.to_vec(), read.damage.to_vec())))
}

fn tree<P: PlatformTestHooks>(p: &P, s: SurfaceId) -> Result<Option<AccessibilityTree>, String> {
    Ok(call("a11y_tree", p.a11y_tree(s))?.cloned())
}

fn stamp(generation: u64) -> Stamp {
    Stamp::new(Epoch::new(7), FocusGen::new(generation))
}

/// A key event for `surface` whose time is `nanos`, which tells events
/// apart.
fn key(surface: SurfaceId, stamp: Stamp, nanos: u64) -> PlatformEvent {
    PlatformEvent::Key {
        surface,
        stamp,
        event: KeyEvent {
            usage: HidUsage::new(0x07, 0x04),
            meaning: KeyMeaning::Char('a'),
            mods: ModSet::EMPTY,
            action: KeyAction::Press,
            time: MonoTime::from_nanos(nanos),
            synthetic: false,
        },
    }
}

fn keys(surface: SurfaceId, from: u64, count: usize) -> Vec<PlatformEvent> {
    (from..)
        .take(count)
        .map(|nanos| key(surface, stamp(1), nanos))
        .collect()
}

fn inject_all<P: PlatformTestHooks>(p: &mut P, events: &[PlatformEvent]) -> Outcome {
    for event in events {
        call("inject", p.inject(*event))?;
    }
    Ok(())
}

fn node(role: Role, label: &str, children: impl IntoIterator<Item = u64>) -> Node {
    let mut node = Node::new(role);
    node.set_label(label);
    node.set_children(children.into_iter().map(NodeId).collect::<Vec<_>>());
    node
}

/// A whole tree of three nodes: a window with two buttons named
/// `first_name` and `second_name`.
fn named_tree(first_name: &str, second_name: &str) -> TreeUpdate {
    TreeUpdate {
        nodes: vec![
            (NodeId(1), node(Role::Window, "window", [2, 3])),
            (NodeId(2), node(Role::Button, first_name, [])),
            (NodeId(3), node(Role::Button, second_name, [])),
        ],
        tree: Some(TreeInfo::new(NodeId(1))),
        tree_id: TreeId::ROOT,
        focus: NodeId(2),
    }
}

/// A tree of `count` nodes, a root and its children, with the tree
/// information when `whole`.
fn flat_tree(count: usize, whole: bool) -> TreeUpdate {
    let last = count as u64;
    let mut nodes = vec![(NodeId(1), node(Role::Window, "window", 2..=last))];
    nodes.extend((2..=last).map(|id| (NodeId(id), node(Role::Label, "label", []))));
    TreeUpdate {
        nodes,
        tree: whole.then(|| TreeInfo::new(NodeId(1))),
        tree_id: TreeId::ROOT,
        focus: NodeId(1),
    }
}

fn injected_events_come_back_in_order<P: PlatformTestHooks>(p: &mut P) -> Outcome {
    let s = settled_surface(p)?;
    let injected = [
        key(s, stamp(1), 1),
        PlatformEvent::FocusIn {
            surface: s,
            stamp: stamp(2),
        },
        key(s, stamp(2), 2),
    ];
    inject_all(p, &injected)?;
    same(
        "the wait after an old key, a focus in and a key",
        wait(p, None)?,
        (WaitEnd::Events, injected.to_vec()),
    )?;
    same("the events of the next wait", wait(p, None)?.1, vec![])
}

fn a_wait_without_events_ends_at_its_deadline_or_is_idle<P: PlatformTestHooks>(
    p: &mut P,
) -> Outcome {
    settle(p)?;
    call("advance_to", p.advance_to(MonoTime::from_nanos(10)))?;
    let now = p.now();
    same(
        "a wait whose deadline is the clock",
        wait(p, Some(now))?,
        (WaitEnd::Deadline, vec![]),
    )?;
    let earlier = MonoTime::from_nanos(p.now().as_nanos().saturating_sub(1));
    same(
        "a wait whose deadline is before the clock",
        wait(p, Some(earlier))?,
        (WaitEnd::Deadline, vec![]),
    )?;
    let later = p.now().saturating_add_nanos(1);
    same(
        "a wait whose deadline is after the clock",
        wait(p, Some(later))?,
        (WaitEnd::Idle, vec![]),
    )?;
    same(
        "a wait without a deadline",
        wait(p, None)?,
        (WaitEnd::Idle, vec![]),
    )
}

fn a_wait_returns_at_most_the_bound_of_events<P: PlatformTestHooks>(p: &mut P) -> Outcome {
    let s = settled_surface(p)?;
    let at_bound = keys(s, 0, MAX_EVENTS_PER_WAIT);
    inject_all(p, &at_bound)?;
    same(
        "the wait after the bound of events",
        wait(p, None)?,
        (WaitEnd::Events, at_bound),
    )?;
    let over = keys(s, 1_000, MAX_EVENTS_PER_WAIT + 1);
    inject_all(p, &over)?;
    let (first, rest) = over.split_at(MAX_EVENTS_PER_WAIT);
    same(
        "the first wait after one event over the bound",
        wait(p, None)?.1,
        first.to_vec(),
    )?;
    same("the next wait", wait(p, None)?.1, rest.to_vec())
}

fn the_clock_reads_what_the_driver_advanced_it_to<P: PlatformTestHooks>(p: &mut P) -> Outcome {
    same("the clock of a new backend", p.now(), MonoTime::ZERO)?;
    let ten = MonoTime::from_nanos(10);
    call("advance_to", p.advance_to(ten))?;
    same("the clock after advancing", p.now(), ten)?;
    wait(p, None)?;
    wait(p, Some(MonoTime::from_nanos(20)))?;
    same("the clock after two waits", p.now(), ten)?;
    p.caps();
    let s = create(p, Setup::FORMATS[0])?;
    call("resource", p.resource(FIRST))?;
    draw_and_present(p, s, 1, &[whole()?])?;
    release(p, s)?;
    call("update", p.update(s, named_tree("a", "b")))?;
    call("inject", p.inject(key(s, stamp(1), 1)))?;
    settle(p)?;
    call("destroy_surface", p.destroy_surface(s))?;
    same("the clock after other port calls", p.now(), ten)?;
    same("advancing to the same time", p.advance_to(ten), Ok(()))?;
    same(
        "advancing to an earlier time",
        p.advance_to(MonoTime::from_nanos(5)),
        Err(PlatformError::InvalidArgument),
    )?;
    same("the clock after that", p.now(), ten)
}

fn surfaces_are_distinct_and_destroyed_ones_stale<P: PlatformTestHooks>(p: &mut P) -> Outcome {
    let a = create(p, Setup::FORMATS[0])?;
    let b = create(p, Setup::FORMATS[0])?;
    ensure(a != b, || format!("two surfaces are both {a:?}"))?;
    call("destroy_surface", p.destroy_surface(a))?;
    let stale = Err(PlatformError::StaleHandle);
    same(
        "destroy_surface of a destroyed surface",
        p.destroy_surface(a),
        stale,
    )?;
    same(
        "buffer of a destroyed surface",
        p.buffer(a).err(),
        Some(PlatformError::StaleHandle),
    )?;
    same(
        "present of a destroyed surface",
        p.present(a, &[whole()?]),
        stale,
    )?;
    same(
        "update of a destroyed surface",
        p.update(a, named_tree("a", "b")),
        stale,
    )?;
    let c = create(p, Setup::FORMATS[0])?;
    ensure(c != a && c != b, || {
        format!("a new surface is {c:?}, which {a:?} or {b:?} was")
    })?;
    for s in [b, c] {
        call("buffer of a live surface", p.buffer(s).map(|_| ()))?;
    }
    // With no surface left, a new one still has an identity of its own.
    for s in [b, c] {
        call("destroy_surface", p.destroy_surface(s))?;
    }
    let d = create(p, Setup::FORMATS[0])?;
    ensure(![a, b, c].contains(&d), || {
        format!("a surface created after the others went is {d:?}")
    })?;
    same(
        "present of the first destroyed surface after that",
        p.present(a, &[whole()?]),
        stale,
    )
}

fn at_most_the_bound_of_surfaces_exist<P: PlatformTestHooks>(p: &mut P) -> Outcome {
    let mut surfaces = Vec::new();
    for _ in 0..MAX_SURFACES {
        surfaces.push(create(p, Setup::FORMATS[0])?);
    }
    for (seed, s) in surfaces.iter().enumerate() {
        draw_and_present(p, *s, seed as u8, &[whole()?])?;
    }
    settle(p)?;
    same(
        "a surface over the bound",
        p.create_surface(request(Setup::FORMATS[0])?),
        Err(PlatformError::Exhausted),
    )?;
    same("the events after the refused request", settle(p)?, vec![])?;
    for s in surfaces {
        call("buffer of a surface at the bound", p.buffer(s).map(|_| ()))?;
        call(
            "present of a surface at the bound",
            p.present(s, &[whole()?]),
        )?;
    }
    Ok(())
}

fn two_surfaces_stay_apart<P: PlatformTestHooks>(p: &mut P) -> Outcome {
    let a = create(p, Setup::FORMATS[0])?;
    let b = create(p, Setup::FORMATS[0])?;
    settle(p)?;
    let (desc_a, bytes_a) = draw_and_present(p, a, 1, &[whole()?])?;
    let (desc_b, bytes_b) = draw_and_present(p, b, 2, &[whole()?])?;
    let whole = vec![whole()?];
    same(
        "the read-back of the first surface",
        read_back(p, a)?,
        Some((desc_a, bytes_a, whole.clone())),
    )?;
    same(
        "the read-back of the second surface",
        read_back(p, b)?,
        Some((desc_b, bytes_b, whole)),
    )?;
    call("update", p.update(a, named_tree("a1", "a2")))?;
    let tree_a = tree(p, a)?;
    call("update", p.update(b, named_tree("b1", "b2")))?;
    same(
        "the first tree after an update of the second",
        tree(p, a)?,
        tree_a.clone(),
    )?;
    let mut tree_b = AccessibilityTree::new(named_tree("b1", "b2")).map_err(|e| e.to_string())?;
    let mut renamed = named_tree("b3", "b2");
    renamed.tree = None;
    call("update", p.update(b, renamed.clone()))?;
    tree_b.apply(renamed).map_err(|e| e.to_string())?;
    same("the second tree", tree(p, b)?, Some(tree_b))?;
    same("the first tree after that", tree(p, a)?, tree_a)?;
    settle(p)?;
    let to_b = key(b, stamp(1), 3);
    call("inject", p.inject(to_b))?;
    same(
        "the events of a key for the second surface",
        wait(p, None)?.1,
        vec![to_b],
    )
}

fn a_buffer_reads_back_as_presented<P: PlatformTestHooks>(p: &mut P) -> Outcome {
    let format = Setup::FORMATS[1];
    let s = create(p, format)?;
    settle(p)?;
    let buffer = call("buffer", p.buffer(s))?;
    let desc = buffer.desc;
    same(
        "the buffer's size and format",
        (desc.width(), desc.height(), desc.format()),
        (SURFACE.0, SURFACE.1, format),
    )?;
    same(
        "the buffer's length",
        buffer.bytes.len(),
        desc.byte_len() as usize,
    )?;
    for seed in [5, 6] {
        let (desc, bytes) = draw_and_present(p, s, seed, &[whole()?])?;
        same(
            "the read-back of the latest presentation",
            read_back(p, s)?,
            Some((desc, bytes, vec![whole()?])),
        )?;
        release(p, s)?;
    }
    Ok(())
}

fn a_presented_buffer_is_busy_until_released<P: PlatformTestHooks>(p: &mut P) -> Outcome {
    let s = settled_surface(p)?;
    draw_and_present(p, s, 3, &[whole()?])?;
    same(
        "buffer before the release",
        p.buffer(s).err(),
        Some(PlatformError::Busy),
    )?;
    let (_, events) = wait(p, None)?;
    ensure(
        events.contains(&PlatformEvent::Released { surface: s }),
        || format!("the wait after the presentation returned {events:?}"),
    )?;
    call("buffer after the release", p.buffer(s).map(|_| ()))
}

fn a_presentation_has_at_most_the_bound_of_rectangles<P: PlatformTestHooks>(p: &mut P) -> Outcome {
    let s = settled_surface(p)?;
    let rects: Vec<DamageRect> = (0..=MAX_RECTS_PER_PRESENT as u32)
        .map(|n| DamageRect::new(n % SURFACE.0, n / SURFACE.0, 1, 1))
        .collect::<Option<_>>()
        .ok_or("the rectangles are not valid")?;
    let at_bound = &rects[..MAX_RECTS_PER_PRESENT];
    let (desc, bytes) = draw_and_present(p, s, 4, at_bound)?;
    release(p, s)?;
    call("buffer", p.buffer(s))?.bytes.fill(0x55);
    same(
        "a presentation of one rectangle over the bound",
        p.present(s, &rects),
        Err(PlatformError::Exhausted),
    )?;
    same("the events after it", settle(p)?, vec![])?;
    same(
        "the read-back after it",
        read_back(p, s)?,
        Some((desc, bytes, at_bound.to_vec())),
    )?;
    call("buffer after it", p.buffer(s).map(|_| ()))
}

fn the_capabilities_stay_and_other_formats_are_unsupported<P: PlatformTestHooks>(
    p: &mut P,
    setup: &Setup,
) -> Outcome {
    let caps = p.caps();
    same("the capabilities", &caps, &setup.caps)?;
    same("a second reading", p.caps(), caps)?;
    for format in Setup::FORMATS {
        create(p, format)?;
    }
    settle(p)?;
    same(
        "a surface in a format outside the capabilities",
        p.create_surface(request(PixelFormat::Rgb565)?),
        Err(PlatformError::Unsupported),
    )?;
    same("the events after the refused request", settle(p)?, vec![])?;
    // The refused request took no surface: the bound still allows the rest.
    for _ in Setup::FORMATS.len()..MAX_SURFACES {
        create(p, Setup::FORMATS[0])?;
    }
    Ok(())
}

fn resources_come_from_the_table<P: PlatformTestHooks>(p: &mut P, setup: &Setup) -> Outcome {
    for (id, bytes) in &setup.resources {
        same(id.name(), p.resource(*id), Ok(bytes.as_slice()))?;
    }
    same(
        "a resource outside the table",
        p.resource(MISSING),
        Err(PlatformError::NotFound),
    )?;
    call(
        "inject_fault",
        p.inject_fault(FaultPort::Resource, PlatformError::NotFound),
    )?;
    same(
        "a resource after an injected missing resource",
        p.resource(FIRST),
        Err(PlatformError::NotFound),
    )?;
    let first = setup.resources.get(&FIRST).ok_or("no first resource")?;
    same(
        "the call after that",
        p.resource(FIRST),
        Ok(first.as_slice()),
    )
}

fn tree_updates_apply_in_order<P: PlatformTestHooks>(p: &mut P) -> Outcome {
    let s = create(p, Setup::FORMATS[0])?;
    let mut partial = named_tree("first", "second");
    partial.tree = None;
    same(
        "a first update without the whole tree",
        p.update(s, partial),
        Err(PlatformError::InvalidArgument),
    )?;
    same("the tree after it", tree(p, s)?, None)?;
    let mut dangling = named_tree("first", "second");
    dangling.nodes.pop();
    same(
        "a first update without a node that the window names",
        p.update(s, dangling),
        Err(PlatformError::InvalidArgument),
    )?;
    same("the tree after that", tree(p, s)?, None)?;
    let whole = named_tree("first", "second");
    let before: BTreeMap<NodeId, Node> = whole.nodes.iter().cloned().collect();
    call("update", p.update(s, whole))?;
    let renamed = node(Role::Button, "renamed", []);
    let increment = TreeUpdate {
        nodes: vec![(NodeId(2), renamed.clone())],
        tree: None,
        tree_id: TreeId::ROOT,
        focus: NodeId(2),
    };
    call("update", p.update(s, increment))?;
    let kept = tree(p, s)?.ok_or("no tree after two updates")?;
    let nodes: BTreeMap<NodeId, Node> = kept.nodes().map(|(id, n)| (id, n.clone())).collect();
    let mut want = before;
    want.insert(NodeId(2), renamed);
    same("the nodes after a renaming update", nodes, want)
}

fn a_tree_has_at_most_the_bound_of_nodes<P: PlatformTestHooks>(p: &mut P) -> Outcome {
    let s = create(p, Setup::FORMATS[0])?;
    call(
        "an update to the bound of nodes",
        p.update(s, flat_tree(MAX_A11Y_NODES, true)),
    )?;
    let before = tree(p, s)?;
    same(
        "the nodes of the tree",
        before.as_ref().map(AccessibilityTree::node_count),
        Some(MAX_A11Y_NODES),
    )?;
    let last = MAX_A11Y_NODES as u64 + 1;
    let increment = TreeUpdate {
        nodes: vec![
            (NodeId(1), node(Role::Window, "window", 2..=last)),
            (NodeId(last), node(Role::Label, "label", [])),
        ],
        tree: None,
        tree_id: TreeId::ROOT,
        focus: NodeId(1),
    };
    same(
        "an increment that adds one node over the bound",
        p.update(s, increment),
        Err(PlatformError::Exhausted),
    )?;
    same("the tree after the increment", tree(p, s)?, before.clone())?;
    // The update holds every node again and one more.
    same(
        "an update to one node over the bound",
        p.update(s, flat_tree(MAX_A11Y_NODES + 1, false)),
        Err(PlatformError::Exhausted),
    )?;
    same("the tree after it", tree(p, s)?, before)
}

fn at_most_the_bound_of_injected_events_wait<P: PlatformTestHooks>(p: &mut P) -> Outcome {
    let s = settled_surface(p)?;
    let at_bound = keys(s, 0, MAX_INJECTED);
    inject_all(p, &at_bound)?;
    same(
        "an injected event over the bound",
        p.inject(key(s, stamp(1), MAX_INJECTED as u64)),
        Err(PlatformError::Exhausted),
    )?;
    // Events that a wait returned no longer count against the bound.
    let (_, first) = wait(p, None)?;
    let refill = keys(s, 2 * MAX_INJECTED as u64, first.len());
    inject_all(p, &refill)?;
    let mut returned = first;
    returned.extend(settle(p)?);
    let mut want = at_bound;
    want.extend(refill);
    same("the returned events", returned, want)?;
    let after = key(s, stamp(1), 3 * MAX_INJECTED as u64);
    call("inject after the queue emptied", p.inject(after))?;
    same("the events after that", settle(p)?, vec![after])
}

fn an_injected_disconnection_ends_the_next_wait<P: PlatformTestHooks>(p: &mut P) -> Outcome {
    settle(p)?;
    call(
        "inject_fault",
        p.inject_fault(FaultPort::Wait, PlatformError::Disconnected),
    )?;
    let mut events = Vec::new();
    same(
        "the wait after an injected disconnection",
        p.wait(None, &mut events),
        Err(PlatformError::Disconnected),
    )?;
    same("shutdown", p.shutdown(), Ok(()))
}

fn request_with_role(role: SurfaceRole, format: PixelFormat) -> Result<SurfaceRequest, String> {
    let size = PixelSize::new(SURFACE.0, SURFACE.1).ok_or("the surface size is not valid")?;
    Ok(SurfaceRequest { role, size, format })
}

fn frame_request_validates_coalesces_and_is_monotonic<P: PlatformTestHooks>(p: &mut P) -> Outcome {
    let s = settled_surface(p)?;
    call("first request_frame", p.request_frame(s))?;
    call("coalesced duplicate request_frame", p.request_frame(s))?;
    let (end, events) = wait(p, None)?;
    same("wait end after request_frame", end, WaitEnd::Events)?;
    let frames: Vec<_> = events
        .iter()
        .filter_map(|e| match *e {
            PlatformEvent::Frame { surface, hint } if surface == s => Some(hint),
            _ => None,
        })
        .collect();
    same("coalesced frame event count", frames.len(), 1)?;
    same("no extra events beside coalesced frame", events.len(), 1)?;
    let first = frames
        .first()
        .copied()
        .ok_or("missing coalesced Frame event")?;

    call("second request_frame", p.request_frame(s))?;
    let (_, second_events) = wait(p, None)?;
    let second = second_events
        .iter()
        .find_map(|e| match *e {
            PlatformEvent::Frame { surface, hint } if surface == s => Some(hint),
            _ => None,
        })
        .ok_or_else(|| format!("missing second Frame event: {second_events:?}"))?;
    ensure(second.target_time >= first.target_time, || {
        format!(
            "FrameHint.target_time decreased: {:?} < {:?}",
            second.target_time, first.target_time
        )
    })?;

    let later = second.target_time.saturating_add_nanos(10_000_000);
    call("advance_to", p.advance_to(later))?;
    call("third request_frame after advance", p.request_frame(s))?;
    let (_, third_events) = wait(p, None)?;
    let third = third_events
        .iter()
        .find_map(|e| match *e {
            PlatformEvent::Frame { surface, hint } if surface == s => Some(hint),
            _ => None,
        })
        .ok_or_else(|| format!("missing third Frame event: {third_events:?}"))?;
    ensure(
        third.target_time >= second.target_time && third.target_time >= later,
        || {
            format!(
                "FrameHint.target_time {:?} did not stay monotonic after clock {:?}",
                third.target_time, later
            )
        },
    )?;

    call("destroy_surface", p.destroy_surface(s))?;
    same(
        "request_frame on destroyed surface",
        p.request_frame(s),
        Err(PlatformError::StaleHandle),
    )
}

fn presentation_feedback_assigns_monotonic_seq_and_delivers_outcomes<P: PlatformTestHooks>(
    p: &mut P,
) -> Outcome {
    let s = settled_surface(p)?;
    let t1_clock = MonoTime::from_nanos(1_000);
    call("advance_to 1_000", p.advance_to(t1_clock))?;
    draw_and_present(p, s, 1, &[whole()?])?;
    let events1 = settle(p)?;
    let fb1: Vec<_> = events1
        .iter()
        .filter_map(|e| match *e {
            PlatformEvent::PresentationFeedback {
                surface,
                commit_seq,
                outcome,
            } if surface == s => Some((commit_seq, outcome)),
            _ => None,
        })
        .collect();
    same("first presentation feedback count", fb1.len(), 1)?;
    let (seq1, out1) = fb1
        .first()
        .copied()
        .ok_or("missing first PresentationFeedback")?;
    let presented_t1 = match out1 {
        PresentationOutcome::Presented { time } => time,
        other => {
            return Err(format!(
                "expected Presented outcome on first present, got {other:?}"
            ));
        }
    };
    ensure(seq1 >= 1, || {
        format!("first commit_seq must be >= 1, got {seq1}")
    })?;
    ensure(presented_t1 >= t1_clock, || {
        format!("presented time {presented_t1:?} preceded clock {t1_clock:?}")
    })?;

    let t2_clock = MonoTime::from_nanos(2_000);
    call("advance_to 2_000", p.advance_to(t2_clock))?;
    draw_and_present(p, s, 2, &[whole()?])?;
    let events2 = settle(p)?;
    let fb2: Vec<_> = events2
        .iter()
        .filter_map(|e| match *e {
            PlatformEvent::PresentationFeedback {
                surface,
                commit_seq,
                outcome,
            } if surface == s => Some((commit_seq, outcome)),
            _ => None,
        })
        .collect();
    same("second presentation feedback count", fb2.len(), 1)?;
    let (seq2, out2) = fb2
        .first()
        .copied()
        .ok_or("missing second PresentationFeedback")?;
    let presented_t2 = match out2 {
        PresentationOutcome::Presented { time } => time,
        other => {
            return Err(format!(
                "expected Presented outcome on second present, got {other:?}"
            ));
        }
    };
    ensure(seq2 > seq1, || {
        format!("commit_seq did not strictly increase: {seq2} <= {seq1}")
    })?;
    ensure(presented_t2 >= presented_t1, || {
        format!("presented time decreased: {presented_t2:?} < {presented_t1:?}")
    })?;

    let discarded = PlatformEvent::PresentationFeedback {
        surface: s,
        commit_seq: seq2.saturating_add(1),
        outcome: PresentationOutcome::Discarded,
    };
    call("inject Discarded feedback", p.inject(discarded))?;
    same(
        "wait after injected Discarded feedback",
        wait(p, None)?,
        (WaitEnd::Events, vec![discarded]),
    )
}

fn clipboard_seals_snapshot_and_negotiates_types<P: PlatformTestHooks>(p: &mut P) -> Outcome {
    let s = settled_surface(p)?;
    same(
        "get_clipboard on empty store",
        p.get_clipboard(s, "text/plain"),
        Ok(None),
    )?;

    let mut source = b"hello kosmo".to_vec();
    let snap = ClipboardSnapshot::new(
        vec!["text/plain".into(), "application/x-kosmo-math".into()],
        source.clone(),
    );
    call("set_clipboard", p.set_clipboard(s, snap))?;
    if let Some(first_byte) = source.first_mut() {
        *first_byte = b'X';
    }

    let mut read_plain = call("get_clipboard text/plain", p.get_clipboard(s, "text/plain"))?
        .ok_or("expected sealed text/plain snapshot")?;
    same(
        "sealed text/plain data",
        &read_plain,
        &ClipboardData::new("text/plain".into(), b"hello kosmo".to_vec()),
    )?;
    if let Some(first_byte) = read_plain.bytes.first_mut() {
        *first_byte = b'Y';
    }

    same(
        "sealed application/x-kosmo-math data after mutating caller copy",
        p.get_clipboard(s, "application/x-kosmo-math"),
        Ok(Some(ClipboardData::new(
            "application/x-kosmo-math".into(),
            b"hello kosmo".to_vec(),
        ))),
    )?;
    for non_matching in [
        "text/html",
        "text",
        "text/plai",
        "text/plain2",
        "TEXT/PLAIN",
    ] {
        same(
            "non-matching MIME type returns Ok(None)",
            p.get_clipboard(s, non_matching),
            Ok(None),
        )?;
    }

    for bad_types in [
        vec![],
        vec!["".to_string()],
        vec!["text plain".to_string()],
        vec!["text\nplain".to_string()],
        vec!["text/\u{00e9}".to_string()],
        vec!["text/plain".to_string(), "text/plain".to_string()],
    ] {
        same(
            "set_clipboard with invalid MIME types",
            p.set_clipboard(s, ClipboardSnapshot::new(bad_types, b"bad".to_vec())),
            Err(PlatformError::InvalidArgument),
        )?;
    }
    for bad_wanted in ["", "text plain", "text\tplain"] {
        same(
            "get_clipboard with invalid MIME type",
            p.get_clipboard(s, bad_wanted),
            Err(PlatformError::InvalidArgument),
        )?;
    }

    let gone = call(
        "create auxiliary surface to destroy",
        p.create_surface(request_with_role(SurfaceRole::Overlay, Setup::FORMATS[0])?),
    )?;
    settle(p)?;
    call("destroy auxiliary surface", p.destroy_surface(gone))?;
    same(
        "set_clipboard on destroyed surface",
        p.set_clipboard(
            gone,
            ClipboardSnapshot::new(vec!["text/plain".into()], b"gone".to_vec()),
        ),
        Err(PlatformError::StaleHandle),
    )?;
    same(
        "get_clipboard on destroyed surface",
        p.get_clipboard(gone, "text/plain"),
        Err(PlatformError::StaleHandle),
    )?;

    same(
        "stored snapshot preserved after errors",
        p.get_clipboard(s, "text/plain"),
        Ok(Some(ClipboardData::new(
            "text/plain".into(),
            b"hello kosmo".to_vec(),
        ))),
    )
}

fn clipboard_enforces_bounds_and_focus_gating<P: PlatformTestHooks>(p: &mut P) -> Outcome {
    same("MAX_CLIPBOARD_BYTES", MAX_CLIPBOARD_BYTES, 4_096)?;
    same("MAX_CLIPBOARD_TYPES", MAX_CLIPBOARD_TYPES, 8)?;
    same("MAX_CLIPBOARD_TYPE_LEN", MAX_CLIPBOARD_TYPE_LEN, 64)?;
    let s1 = create(p, Setup::FORMATS[0])?;
    let settled = settle(p)?;
    let focus_stamp = settled
        .iter()
        .find_map(|e| match *e {
            PlatformEvent::FocusIn { surface, stamp } if surface == s1 => Some(stamp),
            _ => None,
        })
        .ok_or_else(|| format!("missing initial FocusIn for main surface: {settled:?}"))?;

    let exact_types: Vec<String> = (0..MAX_CLIPBOARD_TYPES)
        .map(|i| format!("t/{i:02}/{}", "x".repeat(MAX_CLIPBOARD_TYPE_LEN - 5)))
        .collect();
    let first_type = exact_types
        .first()
        .cloned()
        .ok_or("exact_types must be non-empty")?;
    let exact_bytes = vec![0x5A; MAX_CLIPBOARD_BYTES];
    call(
        "set_clipboard at exact bounds",
        p.set_clipboard(s1, ClipboardSnapshot::new(exact_types, exact_bytes.clone())),
    )?;
    same(
        "get_clipboard at exact bounds",
        p.get_clipboard(s1, &first_type),
        Ok(Some(ClipboardData::new(
            first_type.clone(),
            exact_bytes.clone(),
        ))),
    )?;

    same(
        "set_clipboard over MAX_CLIPBOARD_BYTES",
        p.set_clipboard(
            s1,
            ClipboardSnapshot::new(
                vec!["text/plain".into()],
                vec![0xEE; MAX_CLIPBOARD_BYTES + 1],
            ),
        ),
        Err(PlatformError::Exhausted),
    )?;
    let too_many_types: Vec<String> = (0..=MAX_CLIPBOARD_TYPES)
        .map(|i| format!("text/t{i}"))
        .collect();
    same(
        "set_clipboard over MAX_CLIPBOARD_TYPES",
        p.set_clipboard(s1, ClipboardSnapshot::new(too_many_types, b"over".to_vec())),
        Err(PlatformError::Exhausted),
    )?;
    let too_long_type = "a".repeat(MAX_CLIPBOARD_TYPE_LEN + 1);
    same(
        "set_clipboard over MAX_CLIPBOARD_TYPE_LEN",
        p.set_clipboard(
            s1,
            ClipboardSnapshot::new(vec![too_long_type.clone()], b"over".to_vec()),
        ),
        Err(PlatformError::Exhausted),
    )?;
    same(
        "get_clipboard over MAX_CLIPBOARD_TYPE_LEN",
        p.get_clipboard(s1, &too_long_type),
        Err(PlatformError::Exhausted),
    )?;
    same(
        "exact-bound snapshot preserved after Exhausted rejections",
        p.get_clipboard(s1, &first_type),
        Ok(Some(ClipboardData::new(
            first_type.clone(),
            exact_bytes.clone(),
        ))),
    )?;

    let s2 = call(
        "create unfocused auxiliary surface",
        p.create_surface(request_with_role(SurfaceRole::Overlay, Setup::FORMATS[0])?),
    )?;
    settle(p)?;
    same(
        "unfocused set_clipboard returns InvalidArgument",
        p.set_clipboard(
            s2,
            ClipboardSnapshot::new(vec!["text/plain".into()], b"intruder".to_vec()),
        ),
        Err(PlatformError::InvalidArgument),
    )?;
    same(
        "unfocused get_clipboard returns InvalidArgument",
        p.get_clipboard(s2, &first_type),
        Err(PlatformError::InvalidArgument),
    )?;

    call(
        "inject FocusOut for s1",
        p.inject(PlatformEvent::FocusOut {
            surface: s1,
            stamp: focus_stamp,
        }),
    )?;
    settle(p)?;
    same(
        "get_clipboard after FocusOut returns InvalidArgument",
        p.get_clipboard(s1, &first_type),
        Err(PlatformError::InvalidArgument),
    )?;

    call(
        "inject FocusIn for s2",
        p.inject(PlatformEvent::FocusIn {
            surface: s2,
            stamp: Stamp::new(Epoch::new(1), FocusGen::new(99)),
        }),
    )?;
    settle(p)?;
    same(
        "newly focused surface reads sealed snapshot",
        p.get_clipboard(s2, &first_type),
        Ok(Some(ClipboardData::new(first_type, exact_bytes))),
    )
}

fn surface_roles_validate_parent_anchor_and_bound<P: PlatformTestHooks>(p: &mut P) -> Outcome {
    same("MAX_SURFACES bound", MAX_SURFACES, 8)?;
    let main = settled_surface(p)?;
    // Exact bottom-right edge anchor (x + width == parent width, y + height == parent height).
    let anchor = DamageRect::new(SURFACE.0 - 4, SURFACE.1 - 4, 4, 4).ok_or("valid edge anchor")?;
    let popup = call(
        "create Popup",
        p.create_surface(request_with_role(
            SurfaceRole::Popup {
                parent: main,
                anchor,
            },
            Setup::FORMATS[0],
        )?),
    )?;
    let dialog_parented = call(
        "create parented modal Dialog",
        p.create_surface(request_with_role(
            SurfaceRole::Dialog {
                parent: Some(main),
                modal: true,
            },
            Setup::FORMATS[0],
        )?),
    )?;
    let dialog_unparented = call(
        "create unparented Dialog",
        p.create_surface(request_with_role(
            SurfaceRole::Dialog {
                parent: None,
                modal: false,
            },
            Setup::FORMATS[0],
        )?),
    )?;
    let overlay = call(
        "create Overlay",
        p.create_surface(request_with_role(SurfaceRole::Overlay, Setup::FORMATS[0])?),
    )?;
    let aux_events = settle(p)?;
    for s in [popup, dialog_parented, dialog_unparented, overlay] {
        ensure(
            aux_events
                .iter()
                .any(|e| matches!(*e, PlatformEvent::Configure { surface, .. } if surface == s)),
            || format!("missing Configure for auxiliary surface {s:?}: {aux_events:?}"),
        )?;
        ensure(
            !aux_events
                .iter()
                .any(|e| matches!(*e, PlatformEvent::FocusIn { surface, .. } if surface == s)),
            || format!("auxiliary surface {s:?} unexpectedly stole FocusIn: {aux_events:?}"),
        )?;
    }

    let gone = call(
        "create temporary surface",
        p.create_surface(request_with_role(SurfaceRole::Overlay, Setup::FORMATS[0])?),
    )?;
    settle(p)?;
    call("destroy temporary surface", p.destroy_surface(gone))?;

    same(
        "Popup with stale parent",
        p.create_surface(request_with_role(
            SurfaceRole::Popup {
                parent: gone,
                anchor,
            },
            Setup::FORMATS[0],
        )?),
        Err(PlatformError::StaleHandle),
    )?;
    same(
        "Dialog with stale parent",
        p.create_surface(request_with_role(
            SurfaceRole::Dialog {
                parent: Some(gone),
                modal: false,
            },
            Setup::FORMATS[0],
        )?),
        Err(PlatformError::StaleHandle),
    )?;
    // The platform interface exposes no z-order query; dialog-over-parent
    // stacking is enforced by the scene tree and display server, while
    // create_surface rejects dialogs whose parent or ancestor chain contains
    // an Overlay surface.
    let overlay_popup = call(
        "create Popup parented on Overlay",
        p.create_surface(request_with_role(
            SurfaceRole::Popup {
                parent: overlay,
                anchor,
            },
            Setup::FORMATS[0],
        )?),
    )?;
    for forbidden_parent in [overlay, overlay_popup] {
        for modal in [true, false] {
            same(
                "Dialog with Overlay ancestor",
                p.create_surface(request_with_role(
                    SurfaceRole::Dialog {
                        parent: Some(forbidden_parent),
                        modal,
                    },
                    Setup::FORMATS[0],
                )?),
                Err(PlatformError::InvalidArgument),
            )?;
        }
    }
    call(
        "destroy temporary overlay popup",
        p.destroy_surface(overlay_popup),
    )?;
    let outside_x = DamageRect::new(SURFACE.0 - 1, 0, 2, 1).ok_or("outside_x anchor")?;
    let outside_y = DamageRect::new(0, SURFACE.1 - 1, 1, 2).ok_or("outside_y anchor")?;
    same(
        "Popup with x-overflow anchor",
        p.create_surface(request_with_role(
            SurfaceRole::Popup {
                parent: main,
                anchor: outside_x,
            },
            Setup::FORMATS[0],
        )?),
        Err(PlatformError::InvalidArgument),
    )?;
    same(
        "Popup with y-overflow anchor",
        p.create_surface(request_with_role(
            SurfaceRole::Popup {
                parent: main,
                anchor: outside_y,
            },
            Setup::FORMATS[0],
        )?),
        Err(PlatformError::InvalidArgument),
    )?;

    // 5 live surfaces exist (main, popup, dialog_parented, dialog_unparented, overlay).
    for _ in 5..MAX_SURFACES {
        call(
            "create surface up to MAX_SURFACES",
            p.create_surface(request_with_role(SurfaceRole::Overlay, Setup::FORMATS[0])?),
        )?;
    }
    settle(p)?;
    same(
        "ninth surface over MAX_SURFACES",
        p.create_surface(request_with_role(SurfaceRole::Overlay, Setup::FORMATS[0])?),
        Err(PlatformError::Exhausted),
    )
}

fn surface_closed_delivers_and_drops_backend_queued_on_destroy<P: PlatformTestHooks>(
    p: &mut P,
) -> Outcome {
    let anchor = DamageRect::new(0, 0, 4, 4).ok_or("valid anchor")?;
    let main1 = settled_surface(p)?;
    let popup1 = call(
        "create popup1",
        p.create_surface(request_with_role(
            SurfaceRole::Popup {
                parent: main1,
                anchor,
            },
            Setup::FORMATS[0],
        )?),
    )?;
    settle(p)?;

    let injected_close = PlatformEvent::SurfaceClosed { surface: popup1 };
    call("inject SurfaceClosed", p.inject(injected_close))?;
    same(
        "wait returns injected SurfaceClosed",
        wait(p, None)?,
        (WaitEnd::Events, vec![injected_close]),
    )?;

    call("destroy parent main1", p.destroy_surface(main1))?;
    same(
        "destroying parent queues SurfaceClosed for child popup",
        wait(p, None)?,
        (
            WaitEnd::Events,
            vec![PlatformEvent::SurfaceClosed { surface: popup1 }],
        ),
    )?;
    call("destroy popup1", p.destroy_surface(popup1))?;

    let main2 = settled_surface(p)?;
    let popup2 = call(
        "create popup2",
        p.create_surface(request_with_role(
            SurfaceRole::Popup {
                parent: main2,
                anchor,
            },
            Setup::FORMATS[0],
        )?),
    )?;
    settle(p)?;
    call("destroy parent main2", p.destroy_surface(main2))?;
    let injected_key = key(popup2, stamp(1), 42);
    call("inject key for popup2", p.inject(injected_key))?;
    call(
        "destroy popup2 before wait drops backend-queued SurfaceClosed",
        p.destroy_surface(popup2),
    )?;
    same(
        "wait keeps injected event and drops backend-queued SurfaceClosed",
        settle(p)?,
        vec![injected_key],
    )
}

fn multi_surface_preserves_focus_stamps<P: PlatformTestHooks>(
    p: &mut P,
    support: BackendSupport,
) -> Outcome {
    let s1 = create(p, Setup::FORMATS[0])?;
    let s2 = create(p, Setup::FORMATS[0])?;
    let s3 = if support.overlay_role {
        Some(call(
            "create_surface(Overlay)",
            p.create_surface(request_with_role(SurfaceRole::Overlay, Setup::FORMATS[0])?),
        )?)
    } else {
        same(
            "create_surface(Overlay) unsupported",
            p.create_surface(request_with_role(SurfaceRole::Overlay, Setup::FORMATS[0])?),
            Err(PlatformError::Unsupported),
        )?;
        None
    };
    settle(p)?;

    let st1 = Stamp::new(Epoch::new(3), FocusGen::new(10));
    let st2 = Stamp::new(Epoch::new(3), FocusGen::new(11));
    let mut focus_ins = vec![
        PlatformEvent::FocusIn {
            surface: s1,
            stamp: st1,
        },
        PlatformEvent::FocusIn {
            surface: s2,
            stamp: st2,
        },
    ];
    let mut keys_batch = vec![key(s1, st1, 10), key(s2, st2, 11)];
    let mut focus_outs = vec![
        PlatformEvent::FocusOut {
            surface: s1,
            stamp: st1,
        },
        PlatformEvent::FocusOut {
            surface: s2,
            stamp: st2,
        },
    ];
    if let Some(aux) = s3 {
        let st3 = Stamp::new(Epoch::new(4), FocusGen::new(12));
        focus_ins.push(PlatformEvent::FocusIn {
            surface: aux,
            stamp: st3,
        });
        keys_batch.push(key(aux, st3, 12));
        focus_outs.push(PlatformEvent::FocusOut {
            surface: aux,
            stamp: st3,
        });
    }
    inject_all(p, &focus_ins)?;
    same(
        "multi-surface FocusIn preserves stamps verbatim",
        wait(p, None)?,
        (WaitEnd::Events, focus_ins),
    )?;
    inject_all(p, &keys_batch)?;
    same(
        "multi-surface Key preserves stamps verbatim",
        wait(p, None)?,
        (WaitEnd::Events, keys_batch),
    )?;
    inject_all(p, &focus_outs)?;
    same(
        "multi-surface FocusOut preserves stamps verbatim",
        wait(p, None)?,
        (WaitEnd::Events, focus_outs),
    )
}

fn surface_lost_allows_clean_rebuild_and_preserves_epochs<P: PlatformTestHooks>(
    p: &mut P,
) -> Outcome {
    let old_s = settled_surface(p)?;
    draw_and_present(p, old_s, 1, &[whole()?])?;
    release(p, old_s)?;

    let old_epoch = Epoch::new(1);
    let new_epoch = Epoch::new(2);
    let lost = PlatformEvent::SurfaceLost {
        surface: old_s,
        new_epoch,
    };
    call("inject SurfaceLost", p.inject(lost))?;
    same(
        "wait returns SurfaceLost verbatim",
        wait(p, None)?,
        (WaitEnd::Events, vec![lost]),
    )?;

    call("destroy lost surface", p.destroy_surface(old_s))?;
    let new_s = settled_surface(p)?;
    ensure(new_s != old_s, || {
        format!("rebuilt surface reused old identity {old_s:?}")
    })?;
    same(
        "buffer on destroyed lost surface",
        p.buffer(old_s).err(),
        Some(PlatformError::StaleHandle),
    )?;
    same(
        "destroy_surface on destroyed lost surface",
        p.destroy_surface(old_s),
        Err(PlatformError::StaleHandle),
    )?;

    let (desc, bytes) = draw_and_present(p, new_s, 9, &[whole()?])?;
    same(
        "read_back of rebuilt surface",
        read_back(p, new_s)?,
        Some((desc, bytes, vec![whole()?])),
    )?;
    release(p, new_s)?;

    let old_key = key(new_s, Stamp::new(old_epoch, FocusGen::new(1)), 100);
    let new_key = key(new_s, Stamp::new(new_epoch, FocusGen::new(1)), 101);
    inject_all(p, &[old_key, new_key])?;
    same(
        "old and new epoch stamps are preserved verbatim after rebuild",
        wait(p, None)?,
        (WaitEnd::Events, vec![old_key, new_key]),
    )
}

fn caps_changed_updates_caps_and_surface_validation<P: PlatformTestHooks>(
    p: &mut P,
    setup: &Setup,
) -> Outcome {
    same("initial caps", p.caps(), setup.caps)?;
    ensure(!p.caps().accepts(PixelFormat::Rgb565), || {
        "Rgb565 should not be accepted initially".to_string()
    })?;
    let new_output = PixelSize::new(128, 96).ok_or("valid output size")?;
    let new_caps = PlatformCaps::new(vec![PixelFormat::Rgb565], new_output);
    let changed = PlatformEvent::CapsChanged { caps: new_caps };
    call("inject CapsChanged", p.inject(changed))?;
    same(
        "caps unchanged before wait delivers CapsChanged",
        p.caps(),
        setup.caps,
    )?;
    same(
        "wait delivers CapsChanged",
        wait(p, None)?,
        (WaitEnd::Events, vec![changed]),
    )?;
    same(
        "caps updated after CapsChanged delivery",
        p.caps(),
        new_caps,
    )?;
    call(
        "previously unsupported format now succeeds",
        p.create_surface(request(PixelFormat::Rgb565)?),
    )?;
    same(
        "removed format now returns Unsupported",
        p.create_surface(request(Setup::FORMATS[0])?),
        Err(PlatformError::Unsupported),
    )
}

fn new_fault_ports_fail_once_and_recover<P: PlatformTestHooks>(
    p: &mut P,
    support: BackendSupport,
) -> Outcome {
    let s = settled_surface(p)?;

    // FaultPort::RequestFrame
    call(
        "inject RequestFrame fault",
        p.inject_fault(FaultPort::RequestFrame, PlatformError::Backend),
    )?;
    same(
        "duplicate RequestFrame fault returns Busy",
        p.inject_fault(FaultPort::RequestFrame, PlatformError::Disconnected),
        Err(PlatformError::Busy),
    )?;
    same(
        "request_frame triggers injected fault",
        p.request_frame(s),
        Err(PlatformError::Backend),
    )?;
    same("failed request_frame queues no events", settle(p)?, vec![])?;
    if support.request_frame {
        call(
            "request_frame recovers after single-shot fault",
            p.request_frame(s),
        )?;
        let recovered_events = settle(p)?;
        let recovered_frames = recovered_events
            .iter()
            .filter(|e| matches!(e, PlatformEvent::Frame { surface, .. } if *surface == s))
            .count();
        same(
            "recovered request_frame delivers exactly one Frame event",
            recovered_frames,
            1,
        )?;
    } else {
        same(
            "request_frame returns Unsupported after single-shot fault",
            p.request_frame(s),
            Err(PlatformError::Unsupported),
        )?;
        same(
            "unsupported request_frame queues no events",
            settle(p)?,
            vec![],
        )?;
    }

    // FaultPort::SetClipboard
    call(
        "inject SetClipboard fault",
        p.inject_fault(FaultPort::SetClipboard, PlatformError::Backend),
    )?;
    same(
        "duplicate SetClipboard fault returns Busy",
        p.inject_fault(FaultPort::SetClipboard, PlatformError::Disconnected),
        Err(PlatformError::Busy),
    )?;
    let snap = ClipboardSnapshot::new(vec!["text/plain".into()], b"probe".to_vec());
    same(
        "set_clipboard triggers injected fault",
        p.set_clipboard(s, snap.clone()),
        Err(PlatformError::Backend),
    )?;
    if support.clipboard {
        same(
            "failed set_clipboard leaves clipboard empty",
            p.get_clipboard(s, "text/plain"),
            Ok(None),
        )?;
        call(
            "set_clipboard recovers after single-shot fault",
            p.set_clipboard(s, snap),
        )?;
    } else {
        same(
            "get_clipboard stays Unsupported after failed set_clipboard",
            p.get_clipboard(s, "text/plain"),
            Err(PlatformError::Unsupported),
        )?;
        same(
            "set_clipboard returns Unsupported after single-shot fault",
            p.set_clipboard(s, snap),
            Err(PlatformError::Unsupported),
        )?;
    }

    // FaultPort::GetClipboard
    call(
        "inject GetClipboard fault",
        p.inject_fault(FaultPort::GetClipboard, PlatformError::Backend),
    )?;
    same(
        "duplicate GetClipboard fault returns Busy",
        p.inject_fault(FaultPort::GetClipboard, PlatformError::Disconnected),
        Err(PlatformError::Busy),
    )?;
    same(
        "get_clipboard triggers injected fault",
        p.get_clipboard(s, "text/plain"),
        Err(PlatformError::Backend),
    )?;
    if support.clipboard {
        same(
            "get_clipboard recovers and returns stored snapshot",
            p.get_clipboard(s, "text/plain"),
            Ok(Some(ClipboardData::new(
                "text/plain".into(),
                b"probe".to_vec(),
            ))),
        )
    } else {
        same(
            "get_clipboard returns Unsupported after single-shot fault",
            p.get_clipboard(s, "text/plain"),
            Err(PlatformError::Unsupported),
        )
    }
}
