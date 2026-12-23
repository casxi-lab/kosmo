//! The headless backend of kosmo's platform interface: a backend without a
//! display, whose clock and input come only from the driver that builds it.
//! The script runner and the tests of the framework run on it.
//!
//! - It has no threads, reads no files and reads no real clock. Its clock
//!   starts at 0, and only the driver advances it, through
//!   [`HeadlessBackend::advance_to`] or the test hooks; waiting never
//!   advances it.
//! - [`EventSource::wait`] never blocks: it returns the queued events,
//!   otherwise [`WaitEnd::Deadline`] when the deadline is not later than
//!   the clock, otherwise [`WaitEnd::Idle`]. Events come only from the
//!   driver, through [`HeadlessBackend::inject`] or the test hooks, and
//!   from the backend itself.
//! - It is built with its capabilities, the accepted pixel formats and the
//!   output size, and with the table of its resources, whose bytes
//!   [`ResourceProvider::resource`] returns. Delivering a
//!   [`PlatformEvent::CapsChanged`] updates the capabilities returned by
//!   [`Capabilities::caps`].
//! - It numbers its surfaces from 1 in the order it creates them and never
//!   gives a number twice, so the first surface of a new backend is
//!   surface 1.
//! - Once a surface of the role [`SurfaceRole::Main`] exists, the backend
//!   queues [`PlatformEvent::Configure`] with its size and
//!   [`PlatformEvent::FocusIn`] with the backend's current epoch (initially
//!   [`HEADLESS_EPOCH`], monotonically raised to `new_epoch` when a
//!   [`PlatformEvent::SurfaceLost`] with a greater epoch is delivered) and a
//!   focus generation that counts from 1, so input needs no focus of its
//!   own. Auxiliary roles (`Popup`, `Dialog`, `Overlay`) queue
//!   [`PlatformEvent::Configure`] without stealing focus; destroying a parent
//!   surface queues [`PlatformEvent::SurfaceClosed`] for its child surfaces.
//!   [`HeadlessBackend::close_surface`] rejects [`SurfaceRole::Main`] and
//!   coalesces duplicate pending close notifications per auxiliary surface.
//!   Destroying a surface drops the events that the backend queued for it;
//!   injected events stay.
//! - Each surface has one buffer. [`Presenter::present`] keeps a copy of
//!   the buffer's bytes and the update rectangles as what the surface
//!   presented, which the test hooks read back, and queues
//!   [`PlatformEvent::Released`] followed by
//!   [`PlatformEvent::PresentationFeedback`] with a strictly monotonic
//!   `commit_seq`; until a wait returns `Released`, [`Presenter::buffer`] and
//!   [`Presenter::present`] return [`PlatformError::Busy`].
//!   [`Presenter::request_frame`] coalesces duplicate pending requests per
//!   surface and queues [`PlatformEvent::Frame`] with monotonic
//!   [`FrameHint`] values.
//! - [`ClipboardPort`] seals immutable snapshots in memory for the currently
//!   focused surface, enforcing the platform clipboard bounds.
//! - It keeps the accessibility tree of each surface as an
//!   [`AccessibilityTree`], built from the updates in order.
//! - After [`Platform::shutdown`] every other port method that can fail
//!   returns [`PlatformError::Disconnected`], except the test hooks'
//!   `read_back` and `a11y_tree`, which find no surface and return
//!   [`PlatformError::StaleHandle`]; `shutdown` itself returns `Ok` again and
//!   clears all surfaces, queued events and clipboard state.
//!
//! With the feature `test-hooks`, which only test builds turn on, it
//! implements [`PlatformTestHooks`](kosmo_platform::PlatformTestHooks): a
//! fault injected at a port makes that port's next call return the error
//! once, and a second fault at a port that has one waiting returns
//! [`PlatformError::Busy`]. With the feature, the backend is not `Sync`: it
//! keeps the fault of [`ResourceProvider::resource`], which takes `&self`,
//! in a `Cell`.
//!
//! ```
//! use std::collections::BTreeMap;
//!
//! use kosmo_backend_headless::HeadlessBackend;
//! use kosmo_platform::{
//!     EventSource, PixelSize, PlatformCaps, PlatformEvent, PresentationOutcome, Presenter,
//!     SurfacePort, SurfaceRequest, SurfaceRole, WaitEnd,
//! };
//! use kosmo_types::{DamageRect, MonoTime, PixelFormat};
//!
//! let size = PixelSize::new(4, 2).unwrap();
//! let caps = PlatformCaps::new(vec![PixelFormat::Rgba8Premul], size);
//! let mut backend = HeadlessBackend::new(caps, BTreeMap::new());
//! let request = SurfaceRequest { role: SurfaceRole::Main, size, format: PixelFormat::Rgba8Premul };
//! let surface = backend.create_surface(request).unwrap();
//!
//! let mut events = Vec::new();
//! assert_eq!(backend.wait(None, &mut events), Ok(WaitEnd::Events));
//! assert!(matches!(events[0], PlatformEvent::Configure { .. }));
//! assert!(matches!(events[1], PlatformEvent::FocusIn { .. }));
//!
//! backend.buffer(surface).unwrap().bytes.fill(0xFF);
//! backend.present(surface, &[DamageRect::new(0, 0, 4, 2).unwrap()]).unwrap();
//! events.clear();
//! backend.wait(Some(MonoTime::ZERO), &mut events).unwrap();
//! assert_eq!(
//!     events,
//!     [
//!         PlatformEvent::Released { surface },
//!         PlatformEvent::PresentationFeedback {
//!             surface,
//!             commit_seq: 1,
//!             outcome: PresentationOutcome::Presented {
//!                 time: MonoTime::ZERO,
//!             },
//!         },
//!     ]
//! );
//! assert_eq!(backend.wait(Some(MonoTime::ZERO), &mut events), Ok(WaitEnd::Deadline));
//! ```

#![forbid(unsafe_code)]

extern crate alloc;

use alloc::collections::{BTreeMap, VecDeque};
#[cfg(feature = "test-hooks")]
use core::cell::Cell;

use kosmo_platform::accesskit::TreeUpdate;
use kosmo_platform::{
    AccessibilitySink, AccessibilityTree, Capabilities, ClipboardData, ClipboardPort,
    ClipboardSnapshot, Clock, EventSource, FrameHint, MAX_EVENTS_PER_WAIT, MAX_INJECTED,
    MAX_RECTS_PER_PRESENT, MAX_SURFACES, PixelBufferMut, Platform, PlatformCaps, PlatformError,
    PlatformEvent, PresentationOutcome, Presenter, ResourceId, ResourceProvider, Stamp, SurfaceId,
    SurfacePort, SurfaceRequest, SurfaceRole, WaitEnd, validate_clipboard_type,
};
#[cfg(feature = "test-hooks")]
use kosmo_platform::{FaultPort, PlatformTestHooks, ReadBack};
use kosmo_types::{BufferDesc, DamageRect, Epoch, FocusGen, MonoTime};

/// The initial epoch of the focus stamps that the headless backend gives
/// before any [`PlatformEvent::SurfaceLost`] raises it to a greater epoch.
pub const HEADLESS_EPOCH: Epoch = Epoch::new(1);

/// Default nominal refresh interval reported in [`FrameHint`] (60 Hz).
pub const HEADLESS_FRAME_INTERVAL_NS: u64 = 16_666_667;

/// The headless backend. See the [crate documentation](crate).
#[derive(Debug)]
pub struct HeadlessBackend {
    caps: PlatformCaps,
    resources: BTreeMap<ResourceId, Vec<u8>>,
    clock: MonoTime,
    queue: VecDeque<Queued>,
    /// The injected events in `queue`.
    injected: usize,
    surfaces: BTreeMap<SurfaceId, Surface>,
    epoch: Epoch,
    focused: Option<(SurfaceId, Stamp)>,
    clipboard: Option<ClipboardSnapshot>,
    next_surface: u32,
    next_generation: u64,
    shut_down: bool,
    #[cfg(feature = "test-hooks")]
    faults: BTreeMap<FaultPort, PlatformError>,
    /// The fault of the resource port, whose method takes `&self`.
    #[cfg(feature = "test-hooks")]
    resource_fault: Cell<Option<PlatformError>>,
}

/// A queued event and where it came from.
#[derive(Debug)]
struct Queued {
    event: PlatformEvent,
    origin: Origin,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Origin {
    /// Injected by the driver.
    Injected,
    /// Queued by the backend for the surface when it was created.
    Created(SurfaceId),
    /// The release of the surface's buffer, which frees the buffer when a
    /// wait returns it.
    Release(SurfaceId),
    /// A coalesced frame callback queued by [`Presenter::request_frame`].
    Frame(SurfaceId),
    /// Presentation feedback queued by [`Presenter::present`].
    Feedback(SurfaceId),
    /// A backend-originated close notification for a surface.
    SurfaceClosed(SurfaceId),
}

#[derive(Debug)]
struct Surface {
    role: SurfaceRole,
    desc: BufferDesc,
    buffer: Vec<u8>,
    /// The buffer's bytes and the update rectangles at the last
    /// presentation.
    presented: Option<(Vec<u8>, Vec<DamageRect>)>,
    /// Presented and not released.
    in_flight: bool,
    /// Parent surface for transient roles (`Popup` / `Dialog`), if any.
    parent: Option<SurfaceId>,
    /// Whether a frame callback is already queued for this surface.
    frame_pending: bool,
    /// Whether a backend-originated `SurfaceClosed` is already queued for
    /// this surface.
    close_pending: bool,
    /// Next commit sequence number for [`PlatformEvent::PresentationFeedback`].
    next_commit_seq: u64,
    tree: Option<AccessibilityTree>,
}

impl HeadlessBackend {
    /// A backend with the capabilities `caps` and the resources
    /// `resources`, with its clock at 0, no surfaces and no events.
    pub fn new(caps: PlatformCaps, resources: BTreeMap<ResourceId, Vec<u8>>) -> HeadlessBackend {
        HeadlessBackend {
            caps,
            resources,
            clock: MonoTime::ZERO,
            queue: VecDeque::new(),
            injected: 0,
            surfaces: BTreeMap::new(),
            epoch: HEADLESS_EPOCH,
            focused: None,
            clipboard: None,
            next_surface: 1,
            next_generation: 1,
            shut_down: false,
            #[cfg(feature = "test-hooks")]
            faults: BTreeMap::new(),
            #[cfg(feature = "test-hooks")]
            resource_fault: Cell::new(None),
        }
    }

    /// Queues `event`, with any stamp, after the queued events, as the test
    /// hooks' `inject` does: for a driver of a build without them. Returns
    /// [`PlatformError::Exhausted`] when
    /// [`MAX_INJECTED`](kosmo_platform::MAX_INJECTED) injected events wait
    /// to be returned.
    pub fn inject(&mut self, event: PlatformEvent) -> Result<(), PlatformError> {
        self.live()?;
        if self.injected >= MAX_INJECTED {
            return Err(PlatformError::Exhausted);
        }
        self.queue.push_back(Queued {
            event,
            origin: Origin::Injected,
        });
        self.injected += 1;
        Ok(())
    }

    /// Advances the clock to `time`, as the test hooks' `advance_to` does:
    /// for a driver of a build without them. Returns
    /// [`PlatformError::InvalidArgument`] for a time earlier than the clock.
    pub fn advance_to(&mut self, time: MonoTime) -> Result<(), PlatformError> {
        self.live()?;
        if time < self.clock {
            return Err(PlatformError::InvalidArgument);
        }
        self.clock = time;
        Ok(())
    }

    /// Queues a backend-originated [`PlatformEvent::SurfaceClosed`] for a
    /// live auxiliary surface `s`.
    ///
    /// Returns [`PlatformError::StaleHandle`] when `s` does not exist and
    /// [`PlatformError::InvalidArgument`] when `s` has [`SurfaceRole::Main`].
    /// Repeated calls while a close notification is already queued for `s`
    /// are coalesced into a single event so the queue stays bounded.
    pub fn close_surface(&mut self, s: SurfaceId) -> Result<(), PlatformError> {
        self.live()?;
        let surface = self.surface(s)?;
        if surface.role == SurfaceRole::Main {
            return Err(PlatformError::InvalidArgument);
        }
        if surface.close_pending {
            return Ok(());
        }
        surface.close_pending = true;
        self.queue.push_back(Queued {
            event: PlatformEvent::SurfaceClosed { surface: s },
            origin: Origin::SurfaceClosed(s),
        });
        Ok(())
    }

    fn live(&self) -> Result<(), PlatformError> {
        if self.shut_down {
            Err(PlatformError::Disconnected)
        } else {
            Ok(())
        }
    }

    /// The fault injected at `port`, once.
    #[cfg(feature = "test-hooks")]
    fn fault(&mut self, port: FaultPort) -> Result<(), PlatformError> {
        self.faults.remove(&port).map_or(Ok(()), Err)
    }

    fn surface(&mut self, s: SurfaceId) -> Result<&mut Surface, PlatformError> {
        self.surfaces.get_mut(&s).ok_or(PlatformError::StaleHandle)
    }

    fn require_focused(&self, surface: SurfaceId) -> Result<(), PlatformError> {
        if !self.surfaces.contains_key(&surface) {
            return Err(PlatformError::StaleHandle);
        }
        if self.focused.is_some_and(|(id, _)| id == surface) {
            Ok(())
        } else {
            Err(PlatformError::InvalidArgument)
        }
    }

    /// Returns `true` if `start` or any ancestor along its parent chain has
    /// [`SurfaceRole::Overlay`], bounded by [`MAX_SURFACES`] steps.
    fn has_overlay_ancestor(&self, start: SurfaceId) -> bool {
        let mut current = Some(start);
        for _ in 0..=MAX_SURFACES {
            let Some(id) = current else {
                return false;
            };
            let Some(surface) = self.surfaces.get(&id) else {
                return false;
            };
            if surface.role == SurfaceRole::Overlay {
                return true;
            }
            current = surface.parent;
        }
        false
    }

    /// Currently sealed clipboard media types, or an empty slice when empty.
    pub fn clipboard_offer_types(&self) -> &[String] {
        self.clipboard
            .as_ref()
            .map_or(&[], |snapshot| snapshot.types.as_slice())
    }
}

impl Platform for HeadlessBackend {
    fn shutdown(&mut self) -> Result<(), PlatformError> {
        #[cfg(feature = "test-hooks")]
        self.fault(FaultPort::Shutdown)?;
        self.surfaces.clear();
        self.queue.clear();
        self.injected = 0;
        self.focused = None;
        self.clipboard = None;
        self.shut_down = true;
        Ok(())
    }
}

impl EventSource for HeadlessBackend {
    fn wait(
        &mut self,
        deadline: Option<MonoTime>,
        out: &mut Vec<PlatformEvent>,
    ) -> Result<WaitEnd, PlatformError> {
        self.live()?;
        #[cfg(feature = "test-hooks")]
        self.fault(FaultPort::Wait)?;
        let mut returned = 0;
        while returned < MAX_EVENTS_PER_WAIT {
            let Some(queued) = self.queue.pop_front() else {
                break;
            };
            match queued.origin {
                Origin::Injected => self.injected = self.injected.saturating_sub(1),
                Origin::Created(_) | Origin::Feedback(_) => {}
                Origin::Release(s) => {
                    if let Some(surface) = self.surfaces.get_mut(&s) {
                        surface.in_flight = false;
                    }
                }
                Origin::Frame(s) => {
                    if let Some(surface) = self.surfaces.get_mut(&s) {
                        surface.frame_pending = false;
                    }
                }
                Origin::SurfaceClosed(s) => {
                    if let Some(surface) = self.surfaces.get_mut(&s) {
                        surface.close_pending = false;
                    }
                }
            }
            match queued.event {
                PlatformEvent::FocusIn { surface, stamp } => {
                    if self.surfaces.contains_key(&surface) && stamp.epoch >= self.epoch {
                        self.focused = Some((surface, stamp));
                    }
                }
                PlatformEvent::FocusOut { surface, stamp } => {
                    if self.focused == Some((surface, stamp)) {
                        self.focused = None;
                    }
                }
                PlatformEvent::SurfaceLost { surface, new_epoch } => {
                    if new_epoch > self.epoch {
                        self.epoch = new_epoch;
                    }
                    if self
                        .focused
                        .is_some_and(|(id, stamp)| id == surface || stamp.epoch < self.epoch)
                    {
                        self.focused = None;
                    }
                }
                PlatformEvent::CapsChanged { caps } => {
                    self.caps = caps;
                }
                PlatformEvent::Key { .. }
                | PlatformEvent::Configure { .. }
                | PlatformEvent::Released { .. }
                | PlatformEvent::Frame { .. }
                | PlatformEvent::PresentationFeedback { .. }
                | PlatformEvent::SurfaceClosed { .. } => {}
                _ => {}
            }
            out.push(queued.event);
            returned += 1;
        }
        Ok(if returned > 0 {
            WaitEnd::Events
        } else if deadline.is_some_and(|deadline| deadline <= self.clock) {
            WaitEnd::Deadline
        } else {
            WaitEnd::Idle
        })
    }
}

impl Clock for HeadlessBackend {
    fn now(&self) -> MonoTime {
        self.clock
    }
}

impl SurfacePort for HeadlessBackend {
    fn create_surface(&mut self, req: SurfaceRequest) -> Result<SurfaceId, PlatformError> {
        self.live()?;
        #[cfg(feature = "test-hooks")]
        self.fault(FaultPort::CreateSurface)?;
        if !self.caps.accepts(req.format) {
            return Err(PlatformError::Unsupported);
        }
        let parent = match req.role {
            SurfaceRole::Main | SurfaceRole::Overlay => None,
            SurfaceRole::Popup { parent, anchor } => {
                let owner = self
                    .surfaces
                    .get(&parent)
                    .ok_or(PlatformError::StaleHandle)?;
                let (pw, ph) = (owner.desc.width(), owner.desc.height());
                if u64::from(anchor.x()) + u64::from(anchor.width()) > u64::from(pw)
                    || u64::from(anchor.y()) + u64::from(anchor.height()) > u64::from(ph)
                {
                    return Err(PlatformError::InvalidArgument);
                }
                Some(parent)
            }
            SurfaceRole::Dialog { parent, .. } => {
                if let Some(pid) = parent {
                    if !self.surfaces.contains_key(&pid) {
                        return Err(PlatformError::StaleHandle);
                    }
                    if self.has_overlay_ancestor(pid) {
                        return Err(PlatformError::InvalidArgument);
                    }
                }
                parent
            }
            _ => return Err(PlatformError::Unsupported),
        };
        if self.surfaces.len() >= MAX_SURFACES {
            return Err(PlatformError::Exhausted);
        }
        let (width, height) = (req.size.width(), req.size.height());
        let stride = width
            .checked_mul(req.format.bytes_per_pixel())
            .ok_or(PlatformError::InvalidArgument)?;
        let desc = BufferDesc::new(width, height, stride, req.format)
            .map_err(|_| PlatformError::InvalidArgument)?;
        let len = usize::try_from(desc.byte_len()).map_err(|_| PlatformError::InvalidArgument)?;
        let next = self
            .next_surface
            .checked_add(1)
            .ok_or(PlatformError::Exhausted)?;
        let id = SurfaceId::new(self.next_surface);
        self.next_surface = next;
        self.surfaces.insert(
            id,
            Surface {
                role: req.role,
                desc,
                buffer: vec![0; len],
                presented: None,
                in_flight: false,
                parent,
                frame_pending: false,
                close_pending: false,
                next_commit_seq: 1,
                tree: None,
            },
        );
        self.queue.push_back(Queued {
            event: PlatformEvent::Configure {
                surface: id,
                size: req.size,
            },
            origin: Origin::Created(id),
        });
        if req.role == SurfaceRole::Main {
            let generation = FocusGen::new(self.next_generation);
            self.next_generation = self.next_generation.saturating_add(1);
            self.queue.push_back(Queued {
                event: PlatformEvent::FocusIn {
                    surface: id,
                    stamp: Stamp::new(self.epoch, generation),
                },
                origin: Origin::Created(id),
            });
        }
        Ok(id)
    }

    fn destroy_surface(&mut self, s: SurfaceId) -> Result<(), PlatformError> {
        self.live()?;
        #[cfg(feature = "test-hooks")]
        self.fault(FaultPort::DestroySurface)?;
        self.surfaces.remove(&s).ok_or(PlatformError::StaleHandle)?;
        if self.focused.is_some_and(|(id, _)| id == s) {
            self.focused = None;
        }
        self.queue.retain(|queued| match queued.origin {
            Origin::Injected => true,
            Origin::Created(of)
            | Origin::Release(of)
            | Origin::Frame(of)
            | Origin::Feedback(of)
            | Origin::SurfaceClosed(of) => of != s,
        });
        let mut closed_children = Vec::new();
        for (&child_id, child) in &mut self.surfaces {
            if child.parent == Some(s) {
                child.parent = None;
                if !child.close_pending {
                    child.close_pending = true;
                    closed_children.push(child_id);
                }
            }
        }
        for child_id in closed_children {
            self.queue.push_back(Queued {
                event: PlatformEvent::SurfaceClosed { surface: child_id },
                origin: Origin::SurfaceClosed(child_id),
            });
        }
        Ok(())
    }
}

impl Presenter for HeadlessBackend {
    fn buffer(&mut self, s: SurfaceId) -> Result<PixelBufferMut<'_>, PlatformError> {
        self.live()?;
        #[cfg(feature = "test-hooks")]
        self.fault(FaultPort::Buffer)?;
        let surface = self.surface(s)?;
        if surface.in_flight {
            return Err(PlatformError::Busy);
        }
        Ok(PixelBufferMut {
            desc: surface.desc,
            bytes: &mut surface.buffer,
        })
    }

    fn present(&mut self, s: SurfaceId, damage: &[DamageRect]) -> Result<(), PlatformError> {
        self.live()?;
        #[cfg(feature = "test-hooks")]
        self.fault(FaultPort::Present)?;
        let presented_at = self.clock;
        let surface = self.surface(s)?;
        if surface.in_flight {
            return Err(PlatformError::Busy);
        }
        if damage.len() > MAX_RECTS_PER_PRESENT {
            return Err(PlatformError::Exhausted);
        }
        let (width, height) = (surface.desc.width(), surface.desc.height());
        let outside = |rect: &DamageRect| {
            u64::from(rect.x()) + u64::from(rect.width()) > u64::from(width)
                || u64::from(rect.y()) + u64::from(rect.height()) > u64::from(height)
        };
        if damage.iter().any(outside) {
            return Err(PlatformError::InvalidArgument);
        }
        let next_seq = surface
            .next_commit_seq
            .checked_add(1)
            .ok_or(PlatformError::Exhausted)?;
        let commit_seq = surface.next_commit_seq;
        surface.next_commit_seq = next_seq;
        surface.presented = Some((surface.buffer.clone(), damage.to_vec()));
        surface.in_flight = true;
        self.queue.push_back(Queued {
            event: PlatformEvent::Released { surface: s },
            origin: Origin::Release(s),
        });
        self.queue.push_back(Queued {
            event: PlatformEvent::PresentationFeedback {
                surface: s,
                commit_seq,
                outcome: PresentationOutcome::Presented { time: presented_at },
            },
            origin: Origin::Feedback(s),
        });
        Ok(())
    }

    fn request_frame(&mut self, s: SurfaceId) -> Result<(), PlatformError> {
        self.live()?;
        #[cfg(feature = "test-hooks")]
        self.fault(FaultPort::RequestFrame)?;
        let clock = self.clock;
        let surface = self.surface(s)?;
        if surface.frame_pending {
            return Ok(());
        }
        let target_time = clock.saturating_add_nanos(HEADLESS_FRAME_INTERVAL_NS);
        surface.frame_pending = true;
        self.queue.push_back(Queued {
            event: PlatformEvent::Frame {
                surface: s,
                hint: FrameHint {
                    target_time,
                    interval_ns: HEADLESS_FRAME_INTERVAL_NS,
                },
            },
            origin: Origin::Frame(s),
        });
        Ok(())
    }
}

impl Capabilities for HeadlessBackend {
    fn caps(&self) -> PlatformCaps {
        self.caps
    }
}

impl ResourceProvider for HeadlessBackend {
    fn resource(&self, id: ResourceId) -> Result<&[u8], PlatformError> {
        self.live()?;
        #[cfg(feature = "test-hooks")]
        if let Some(error) = self.resource_fault.take() {
            return Err(error);
        }
        self.resources
            .get(&id)
            .map(Vec::as_slice)
            .ok_or(PlatformError::NotFound)
    }
}

impl AccessibilitySink for HeadlessBackend {
    fn update(&mut self, surface: SurfaceId, update: TreeUpdate) -> Result<(), PlatformError> {
        self.live()?;
        #[cfg(feature = "test-hooks")]
        self.fault(FaultPort::Update)?;
        let surface = self.surface(surface)?;
        match &mut surface.tree {
            Some(tree) => tree.apply(update),
            None => {
                surface.tree = Some(AccessibilityTree::new(update)?);
                Ok(())
            }
        }
    }
}

impl ClipboardPort for HeadlessBackend {
    fn set_clipboard(
        &mut self,
        surface: SurfaceId,
        snapshot: ClipboardSnapshot,
    ) -> Result<(), PlatformError> {
        self.live()?;
        #[cfg(feature = "test-hooks")]
        self.fault(FaultPort::SetClipboard)?;
        self.require_focused(surface)?;
        snapshot.validate()?;
        self.clipboard = Some(snapshot);
        Ok(())
    }

    fn get_clipboard(
        &mut self,
        surface: SurfaceId,
        wanted_type: &str,
    ) -> Result<Option<ClipboardData>, PlatformError> {
        self.live()?;
        #[cfg(feature = "test-hooks")]
        self.fault(FaultPort::GetClipboard)?;
        self.require_focused(surface)?;
        validate_clipboard_type(wanted_type)?;
        Ok(self.clipboard.as_ref().and_then(|snapshot| {
            snapshot
                .types
                .iter()
                .any(|tag| tag == wanted_type)
                .then(|| ClipboardData::new(wanted_type.to_owned(), snapshot.bytes.clone()))
        }))
    }
}

#[cfg(feature = "test-hooks")]
impl PlatformTestHooks for HeadlessBackend {
    fn inject(&mut self, e: PlatformEvent) -> Result<(), PlatformError> {
        HeadlessBackend::inject(self, e)
    }

    fn advance_to(&mut self, time: MonoTime) -> Result<(), PlatformError> {
        HeadlessBackend::advance_to(self, time)
    }

    fn read_back(&self, s: SurfaceId) -> Result<Option<ReadBack<'_>>, PlatformError> {
        let surface = self.surfaces.get(&s).ok_or(PlatformError::StaleHandle)?;
        Ok(surface.presented.as_ref().map(|(bytes, damage)| ReadBack {
            desc: surface.desc,
            bytes,
            damage,
        }))
    }

    fn inject_fault(&mut self, port: FaultPort, error: PlatformError) -> Result<(), PlatformError> {
        self.live()?;
        if port == FaultPort::Resource {
            if self.resource_fault.get().is_some() {
                return Err(PlatformError::Busy);
            }
            self.resource_fault.set(Some(error));
        } else {
            if self.faults.contains_key(&port) {
                return Err(PlatformError::Busy);
            }
            self.faults.insert(port, error);
        }
        Ok(())
    }

    fn a11y_tree(&self, s: SurfaceId) -> Result<Option<&AccessibilityTree>, PlatformError> {
        let surface = self.surfaces.get(&s).ok_or(PlatformError::StaleHandle)?;
        Ok(surface.tree.as_ref())
    }
}

#[cfg(test)]
mod tests {
    use kosmo_platform::PixelSize;
    use kosmo_types::PixelFormat;

    use super::*;

    #[test]
    fn shutdown_clears_clipboard_and_focus_state() {
        let size = PixelSize::new(8, 6).unwrap();
        let caps = PlatformCaps::new(vec![PixelFormat::Rgba8Premul], size);
        let mut backend = HeadlessBackend::new(caps, BTreeMap::new());
        let s = backend
            .create_surface(SurfaceRequest {
                role: SurfaceRole::Main,
                size,
                format: PixelFormat::Rgba8Premul,
            })
            .unwrap();
        let mut events = Vec::new();
        backend.wait(None, &mut events).unwrap();
        backend
            .set_clipboard(
                s,
                ClipboardSnapshot::new(vec!["text/plain".into()], b"secret".to_vec()),
            )
            .unwrap();
        assert!(backend.clipboard.is_some());
        assert!(backend.focused.is_some());

        backend.shutdown().unwrap();
        assert!(backend.clipboard.is_none());
        assert!(backend.focused.is_none());
        assert!(backend.surfaces.is_empty());
        assert!(backend.queue.is_empty());
    }

    #[test]
    fn present_refuses_commit_seq_overflow_without_mutating_surface() {
        let size = PixelSize::new(4, 4).unwrap();
        let caps = PlatformCaps::new(vec![PixelFormat::Rgba8Premul], size);
        let mut backend = HeadlessBackend::new(caps, BTreeMap::new());
        let s = backend
            .create_surface(SurfaceRequest {
                role: SurfaceRole::Main,
                size,
                format: PixelFormat::Rgba8Premul,
            })
            .unwrap();
        let mut events = Vec::new();
        backend.wait(None, &mut events).unwrap();
        backend.surfaces.get_mut(&s).unwrap().next_commit_seq = u64::MAX;

        let whole = DamageRect::new(0, 0, 4, 4).unwrap();
        assert_eq!(backend.present(s, &[whole]), Err(PlatformError::Exhausted));
        assert!(!backend.surfaces[&s].in_flight);
        assert!(backend.surfaces[&s].presented.is_none());
    }

    #[test]
    fn destroy_parent_clears_child_parent_link() {
        let size = PixelSize::new(8, 8).unwrap();
        let caps = PlatformCaps::new(vec![PixelFormat::Rgba8Premul], size);
        let mut backend = HeadlessBackend::new(caps, BTreeMap::new());
        let main = backend
            .create_surface(SurfaceRequest {
                role: SurfaceRole::Main,
                size,
                format: PixelFormat::Rgba8Premul,
            })
            .unwrap();
        let popup = backend
            .create_surface(SurfaceRequest {
                role: SurfaceRole::Popup {
                    parent: main,
                    anchor: DamageRect::new(0, 0, 4, 4).unwrap(),
                },
                size,
                format: PixelFormat::Rgba8Premul,
            })
            .unwrap();
        assert_eq!(backend.surfaces[&popup].parent, Some(main));
        let mut events = Vec::new();
        backend.wait(None, &mut events).unwrap();
        assert!(backend.focused.is_some());
        backend.destroy_surface(main).unwrap();
        assert_eq!(backend.surfaces[&popup].parent, None);
        assert!(backend.focused.is_none());
    }
}
