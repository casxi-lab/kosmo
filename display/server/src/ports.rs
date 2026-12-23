//! Server-side device, session transport, and stop-port traits.
//!
//! These traits form the boundary between `kosmo-server` (`forbid(unsafe_code)`)
//! and platform/backend crates (`kosmo-server-headless`, `kosmo-server-host`, or
//! krepi integration). Signatures use only types defined here and in
//! `kosmo-types` (never `kosmo-proto` wire types and never host/krepi OS types).
//! The rules of each port are in `docs/architecture.md` under "Device ports".

use kosmo_focus::ReservedKind;
use kosmo_types::{HidUsage, InputRecord, MonoTime, PixelFormat};

/// Maximum number of outputs exposed by a single [`DisplayDevice`] instance in 0.1.
pub const MAX_OUTPUTS: usize = 4;

/// Maximum number of damage rectangles passed to a single [`DisplayDevice::commit`].
pub const MAX_COMMIT_RECTS: usize = 16;

/// Maximum number of simultaneously pressed keys returned by [`InputDevice::query_state`].
pub const MAX_PRESSED: usize = 32;

/// Outcome of [`ServerHost::wait`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ServerWaitEnd {
    /// At least one port has work ready to process.
    Ready,
    /// No work arrived before the requested deadline.
    Deadline,
    /// No work is pending and a non-blocking/headless host has nothing to wait for.
    Idle,
}

/// Simultaneous mutable borrows of every port hosted by a [`ServerHost`].
pub struct HostPartsMut<'a, D, I, T, S> {
    /// Display device instances.
    pub displays: &'a mut [D],
    /// Input device instances.
    pub inputs: &'a mut [I],
    /// Client session transport.
    pub transport: &'a mut T,
    /// Supervisor stop-request port.
    pub stop_port: &'a mut S,
}

/// Root server host port bundling the single monotonic clock, unified wait,
/// and all device/transport/stop ports.
///
/// The server has one thread and cannot block on several ports, so
/// [`ServerHost::wait`] is the only method of any port that may block.
pub trait ServerHost {
    /// Display device port implementation.
    type Display: DisplayDevice;
    /// Input device port implementation.
    type Input: InputDevice;
    /// Client session transport implementation.
    type Transport: SessionTransport;
    /// Supervisor stop-request port implementation.
    type Stop: StopPort;

    /// Current reading of the server's monotonic clock.
    fn now(&self) -> MonoTime;

    /// Waits until any port has work ready or `deadline` is reached.
    ///
    /// Headless hosts never block on wall time and return `Ready`, `Deadline`,
    /// or `Idle` immediately.
    fn wait(&mut self, deadline: Option<MonoTime>) -> ServerWaitEnd;

    /// Read-only slice of display device instances.
    fn displays(&self) -> &[Self::Display];

    /// Mutable slice of display device instances.
    fn displays_mut(&mut self) -> &mut [Self::Display];

    /// Read-only slice of input device instances.
    fn inputs(&self) -> &[Self::Input];

    /// Mutable slice of input device instances.
    fn inputs_mut(&mut self) -> &mut [Self::Input];

    /// Read-only reference to the session transport.
    fn transport(&self) -> &Self::Transport;

    /// Mutable reference to the session transport.
    fn transport_mut(&mut self) -> &mut Self::Transport;

    /// Read-only reference to the stop-request port.
    fn stop_port(&self) -> &Self::Stop;

    /// Mutable reference to the stop-request port.
    fn stop_port_mut(&mut self) -> &mut Self::Stop;

    /// Splits the host into simultaneous mutable borrows of all its ports.
    fn parts_mut(
        &mut self,
    ) -> HostPartsMut<'_, Self::Display, Self::Input, Self::Transport, Self::Stop>;
}

/// Non-zero epoch of a display or input device service instance.
///
/// Value `0` is invalid and rejected by [`DeviceEpoch::new`]. Epochs
/// have equality-only semantics (`!=` indicates a device service restart or
/// handover) and carry no ordering guarantee.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DeviceEpoch(u64);

impl DeviceEpoch {
    /// Wraps a raw epoch value, returning `None` for `0`.
    pub const fn new(raw: u64) -> Option<Self> {
        if raw == 0 { None } else { Some(Self(raw)) }
    }

    /// Returns the non-zero epoch integer.
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// Output identifier within a [`DisplayDevice`] instance.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OutputId(pub u32);

/// Handle to a scanout buffer allocated by a [`DisplayDevice`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ScanoutId(pub u64);

/// Identifier for an in-flight atomic display commit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CommitId(pub u64);

/// Display panel power state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PanelPower {
    /// Panel active and scanning out.
    On,
    /// Panel in low-power standby.
    Standby,
    /// Panel powered off.
    Off,
}

/// The 8 planar dihedral symmetries for scanout hardware transform capabilities.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Transform {
    /// No rotation or reflection.
    Identity,
    /// 90-degree clockwise rotation.
    Rotate90,
    /// 180-degree rotation.
    Rotate180,
    /// 270-degree clockwise rotation.
    Rotate270,
    /// Horizontal reflection.
    FlipX,
    /// Horizontal reflection followed by 90-degree clockwise rotation.
    FlipXRotate90,
    /// Horizontal reflection followed by 180-degree rotation (vertical flip).
    FlipXRotate180,
    /// Horizontal reflection followed by 270-degree clockwise rotation.
    FlipXRotate270,
}

impl Transform {
    /// All 8 planar symmetries.
    pub const ALL: [Transform; 8] = [
        Transform::Identity,
        Transform::Rotate90,
        Transform::Rotate180,
        Transform::Rotate270,
        Transform::FlipX,
        Transform::FlipXRotate90,
        Transform::FlipXRotate180,
        Transform::FlipXRotate270,
    ];

    const fn bit(self) -> u8 {
        match self {
            Transform::Identity => 1 << 0,
            Transform::Rotate90 => 1 << 1,
            Transform::Rotate180 => 1 << 2,
            Transform::Rotate270 => 1 << 3,
            Transform::FlipX => 1 << 4,
            Transform::FlipXRotate90 => 1 << 5,
            Transform::FlipXRotate180 => 1 << 6,
            Transform::FlipXRotate270 => 1 << 7,
        }
    }
}

/// Bitset of [`Transform`] values supported by an output's scanout hardware.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TransformSet(u8);

impl TransformSet {
    /// Empty transform set.
    pub const EMPTY: TransformSet = TransformSet(0);
    /// Transform set containing only [`Transform::Identity`].
    pub const IDENTITY: TransformSet = TransformSet(Transform::Identity.bit());
    /// Transform set containing all 8 planar symmetries.
    pub const ALL: TransformSet = TransformSet(0xFF);

    /// Returns a copy with `transform` added.
    pub const fn with(self, transform: Transform) -> Self {
        Self(self.0 | transform.bit())
    }

    /// Whether `transform` is in the set.
    pub const fn contains(self, transform: Transform) -> bool {
        (self.0 & transform.bit()) != 0
    }

    /// Raw bitmask.
    pub const fn bits(self) -> u8 {
        self.0
    }

    /// Constructs a transform set from raw bits.
    pub const fn from_bits(bits: u8) -> Self {
        Self(bits)
    }
}

/// Bitset of [`PixelFormat`] values supported for scanout on an output.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PixelFormatSet(u8);

impl PixelFormatSet {
    /// Empty pixel-format set.
    pub const EMPTY: PixelFormatSet = PixelFormatSet(0);
    /// Set containing all four v0 pixel formats.
    pub const ALL: PixelFormatSet = PixelFormatSet(0b1111);

    const fn bit_for(format: PixelFormat) -> u8 {
        match format {
            PixelFormat::Rgba8Premul => 1 << 0,
            PixelFormat::Xrgb8888 => 1 << 1,
            PixelFormat::Rgb565 => 1 << 2,
            PixelFormat::Argb8888Premul => 1 << 3,
            _ => 0,
        }
    }

    /// Constructs a set containing a single format.
    pub const fn from_format(format: PixelFormat) -> Self {
        Self(Self::bit_for(format))
    }

    /// Returns a copy with `format` added.
    pub const fn with(self, format: PixelFormat) -> Self {
        Self(self.0 | Self::bit_for(format))
    }

    /// Whether `format` is contained in the set.
    pub const fn contains(self, format: PixelFormat) -> bool {
        let bit = Self::bit_for(format);
        bit != 0 && (self.0 & bit) != 0
    }

    /// Whether the set has no supported formats.
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Number of formats in the set.
    pub const fn len(self) -> usize {
        self.0.count_ones() as usize
    }
}

/// Active display mode of an output.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DisplayMode {
    /// Width in pixels (`> 0`).
    pub width: u32,
    /// Height in pixels (`> 0`).
    pub height: u32,
    /// Refresh rate in millihertz (`> 0`, e.g. `60_000` for 60 Hz).
    pub refresh_mhz: u32,
}

impl DisplayMode {
    /// Frame period in nanoseconds rounded to the nearest nanosecond:
    /// `round(10^12 / refresh_mhz)`, or `None` when `refresh_mhz == 0`.
    pub const fn frame_period_ns(&self) -> Option<u64> {
        if self.refresh_mhz == 0 {
            return None;
        }
        let hz = self.refresh_mhz as u128;
        let ns = (1_000_000_000_000u128 + hz / 2) / hz;
        if ns > u64::MAX as u128 {
            None
        } else {
            Some(ns as u64)
        }
    }
}

/// Optional/subset capabilities advertised by a [`DisplayDevice`].
///
/// The server chooses its fallback for a missing capability from these values,
/// never by waiting for an event that does not come.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DisplayCapabilities {
    /// Whether the device delivers [`DisplayEvent::Vblank`] events.
    pub vblank: bool,
    /// Whether the device delivers [`DisplayEvent::Released`] events.
    pub released: bool,
    /// Maximum scanout buffers allocatable per output (`>= 1`).
    pub max_scanouts: u32,
    /// Whether [`DisplayDevice::set_power`] is supported.
    pub panel_power: bool,
}

impl DisplayCapabilities {
    /// Minimum framebuffer subset profile: no vblank or release events, one scanout
    /// buffer per output, and no panel power.
    pub const SUBSET_PROFILE: DisplayCapabilities = DisplayCapabilities {
        vblank: false,
        released: false,
        max_scanouts: 1,
        panel_power: false,
    };
}

/// Description of one output on a [`DisplayDevice`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct OutputInfo {
    /// Output identifier.
    pub id: OutputId,
    /// Current fixed mode.
    pub mode: DisplayMode,
    /// Formats accepted for scanout allocation on this output.
    pub formats: PixelFormatSet,
    /// Hardware transforms supported by this output (must include `Identity`).
    pub transforms: TransformSet,
}

/// Snapshot of a [`DisplayDevice`] instance's epoch, capabilities, and outputs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DisplayInfo {
    /// Current device service epoch (`>= 1`).
    pub epoch: DeviceEpoch,
    /// Device capabilities.
    pub capabilities: DisplayCapabilities,
    /// Active outputs (`1..=MAX_OUTPUTS`).
    pub outputs: Vec<OutputInfo>,
}

impl DisplayInfo {
    /// Validates structural invariants required by DP02.
    pub fn validate(&self) -> Result<(), DeviceError> {
        if self.capabilities.max_scanouts == 0 {
            return Err(DeviceError::InvalidArgument);
        }
        if self.outputs.is_empty() || self.outputs.len() > MAX_OUTPUTS {
            return Err(DeviceError::InvalidArgument);
        }
        for (i, output) in self.outputs.iter().enumerate() {
            if output.mode.width == 0 || output.mode.height == 0 || output.mode.refresh_mhz == 0 {
                return Err(DeviceError::InvalidArgument);
            }
            if output.formats.is_empty() {
                return Err(DeviceError::InvalidArgument);
            }
            if !output.transforms.contains(Transform::Identity) {
                return Err(DeviceError::InvalidArgument);
            }
            if self
                .outputs
                .get(..i)
                .is_some_and(|prev| prev.iter().any(|other| other.id == output.id))
            {
                return Err(DeviceError::InvalidArgument);
            }
        }
        Ok(())
    }
}

/// Metadata for an allocated scanout buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Scanout {
    /// Handle identifying this scanout buffer.
    pub id: ScanoutId,
    /// Output for which the buffer was allocated.
    pub output: OutputId,
    /// Device epoch in which this handle is valid.
    pub epoch: DeviceEpoch,
    /// Buffer width in pixels.
    pub width: u32,
    /// Buffer height in pixels.
    pub height: u32,
    /// Row stride in bytes (`>= width * format.bytes_per_pixel()`).
    pub stride: u32,
    /// Pixel format of the scanout buffer.
    pub format: PixelFormat,
}

/// Rectangle in scanout pixel coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ScanoutRect {
    /// Leftmost pixel column.
    pub x: u32,
    /// Topmost pixel row.
    pub y: u32,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
}

impl ScanoutRect {
    /// Constructs a [`ScanoutRect`].
    pub const fn new(x: u32, y: u32, width: u32, height: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// Whether this rectangle is non-empty and fits completely within `width` by `height`.
    pub const fn fits_in(self, width: u32, height: u32) -> bool {
        if self.width == 0 || self.height == 0 {
            return false;
        }
        let right = (self.x as u64) + (self.width as u64);
        let bottom = (self.y as u64) + (self.height as u64);
        right <= width as u64 && bottom <= height as u64
    }
}

/// Event emitted by a [`DisplayDevice`].
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DisplayEvent {
    /// An atomic commit became active on scanout at `time`.
    #[non_exhaustive]
    Completed {
        /// Identifier returned by [`DisplayDevice::commit`].
        commit: CommitId,
        /// Monotonic timestamp when presentation completed.
        time: MonoTime,
    },
    /// Hardware or timer-synthesized vblank for `output`.
    #[non_exhaustive]
    Vblank {
        /// Output whose vblank fired.
        output: OutputId,
        /// Monotonic timestamp of the vblank.
        time: MonoTime,
    },
    /// A scanout buffer is no longer being read by scanout hardware.
    #[non_exhaustive]
    Released {
        /// Released scanout handle.
        scanout: ScanoutId,
    },
    /// Another holder (such as a recovery client) took over scanout ownership.
    #[non_exhaustive]
    HolderLost,
    /// Device service restarted or returned scanout ownership under a new epoch.
    #[non_exhaustive]
    EpochChanged {
        /// New device epoch (`>= 1`).
        epoch: DeviceEpoch,
    },
}

impl DisplayEvent {
    /// Constructs [`DisplayEvent::Completed`].
    pub const fn completed(commit: CommitId, time: MonoTime) -> Self {
        Self::Completed { commit, time }
    }

    /// Constructs [`DisplayEvent::Vblank`].
    pub const fn vblank(output: OutputId, time: MonoTime) -> Self {
        Self::Vblank { output, time }
    }

    /// Constructs [`DisplayEvent::Released`].
    pub const fn released(scanout: ScanoutId) -> Self {
        Self::Released { scanout }
    }

    /// Constructs [`DisplayEvent::HolderLost`].
    pub const fn holder_lost() -> Self {
        Self::HolderLost
    }

    /// Constructs [`DisplayEvent::EpochChanged`].
    pub const fn epoch_changed(epoch: DeviceEpoch) -> Self {
        Self::EpochChanged { epoch }
    }
}

/// Error returned by display and input device port operations.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DeviceError {
    /// Another commit is already in flight on the target output.
    Busy,
    /// Operation or pixel format is not supported by this device.
    Unsupported,
    /// Server does not currently hold ownership of the device.
    NotHolder,
    /// Handle belongs to an older epoch or is no longer valid.
    StaleHandle,
    /// Invalid output, rectangle, stride, or slice length.
    InvalidArgument,
    /// Device capacity (such as `max_scanouts`) has been reached.
    Exhausted,
    /// Backend/device failure.
    Failed,
}

/// Display device port representing a single display engine service.
pub trait DisplayDevice {
    /// Returns current epoch, capabilities, and output descriptions.
    fn info(&self) -> DisplayInfo;

    /// Allocates a scanout buffer for `output` in `format`.
    fn alloc_scanout(
        &mut self,
        output: OutputId,
        format: PixelFormat,
    ) -> Result<Scanout, DeviceError>;

    /// Copies converted pixel rows for `rect` from `src` into `scanout`.
    fn write_scanout(
        &mut self,
        scanout: ScanoutId,
        rect: ScanoutRect,
        src: &[u8],
        src_stride: u32,
    ) -> Result<(), DeviceError>;

    /// Submits `scanout` with `damage` rectangles (at most [`MAX_COMMIT_RECTS`]) atomically to `output`.
    fn commit(
        &mut self,
        output: OutputId,
        scanout: ScanoutId,
        damage: &[ScanoutRect],
    ) -> Result<CommitId, DeviceError>;

    /// Sets panel power state for `output`.
    fn set_power(&mut self, output: OutputId, power: PanelPower) -> Result<(), DeviceError>;

    /// Non-blockingly appends pending display events to `out` and returns the count appended.
    fn take_events(&mut self, out: &mut Vec<DisplayEvent>) -> usize;
}

/// Category of an input device service.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum InputKind {
    /// Full keyboard device.
    Keyboard,
    /// Dedicated button/switch device (e.g. GPIO stop button).
    Buttons,
}

/// Keymap layout hint carried by [`InputDeviceInfo`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LayoutHint(pub u32);

/// Reserved physical key registered in an input device's configuration.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ReservedKeyEntry {
    /// Physical HID usage.
    pub usage: HidUsage,
    /// Reserved key role (`Stop` or `System`).
    pub kind: ReservedKind,
}

/// Description of an [`InputDevice`] instance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputDeviceInfo {
    /// Current device epoch (`>= 1`).
    pub epoch: DeviceEpoch,
    /// Device kind.
    pub kind: InputKind,
    /// Layout selection hint.
    pub layout: LayoutHint,
    /// Reserved physical keys configured on this device.
    pub reserved_keys: Vec<ReservedKeyEntry>,
}

/// Lifecycle event emitted by an [`InputDevice`].
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum InputEvent {
    /// Input device service restarted under a new epoch; stale records were dropped.
    #[non_exhaustive]
    EpochChanged {
        /// New device epoch (`>= 1`).
        epoch: DeviceEpoch,
    },
    /// Input device disappeared.
    #[non_exhaustive]
    Removed,
}

impl InputEvent {
    /// Constructs [`InputEvent::EpochChanged`].
    pub const fn epoch_changed(epoch: DeviceEpoch) -> Self {
        Self::EpochChanged { epoch }
    }

    /// Constructs [`InputEvent::Removed`].
    pub const fn removed() -> Self {
        Self::Removed
    }
}

/// Input device port representing a single input device service.
pub trait InputDevice {
    /// Returns the device's epoch, kind, layout hint, and configured reserved keys.
    fn info(&self) -> InputDeviceInfo;

    /// Non-blockingly appends queued [`InputRecord`]s to `out` and returns the count appended.
    fn take_records(&mut self, out: &mut Vec<InputRecord>) -> usize;

    /// Queries currently pressed key usages (at most [`MAX_PRESSED`]), appending them to `out`.
    fn query_state(&self, out: &mut Vec<HidUsage>) -> Result<(), DeviceError>;

    /// Non-blockingly appends pending [`InputEvent`]s to `out` and returns the count appended.
    fn take_events(&mut self, out: &mut Vec<InputEvent>) -> usize;
}

/// Connection identifier returned by [`SessionTransport::accept`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ConnId(pub u64);

/// Authenticated peer identifier provided by the transport/kernel endpoint.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PeerId(pub u64);

/// Newly accepted client connection with its authenticated peer identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Accepted {
    /// Connection handle.
    pub conn: ConnId,
    /// Authenticated peer identity.
    pub peer: PeerId,
}

/// Synchronous call frame received via [`SessionTransport::take_call`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Call<M> {
    /// Byte length of the call frame written into the caller's slice.
    pub len: usize,
    /// Optional memory-object handle attached to the call.
    pub memory: Option<M>,
}

/// Source rectangle parameters for [`SessionTransport::copy_rows`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CopySource {
    /// Base byte offset within the memory object.
    pub offset: u64,
    /// Row stride in bytes.
    pub stride: u32,
    /// Bytes per pixel (`2` or `4`).
    pub bytes_per_pixel: u32,
    /// Leftmost source pixel column.
    pub x: u32,
    /// Topmost source pixel row.
    pub y: u32,
    /// Rectangle width in pixels.
    pub width: u32,
    /// Rectangle height in pixels.
    pub height: u32,
}

/// Fault returned by [`SessionTransport::copy_rows`] when client buffer memory cannot be read.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CopyFault {
    /// Requested rectangle or stride exceeds the memory object bounds.
    OutOfBounds,
    /// Shared memory mapping fault or revoked access during copy.
    MappingFault,
}

/// Error returned by [`SessionTransport::reply`] or [`SessionTransport::post`].
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TransportError {
    /// Connection is unknown or already closed.
    UnknownConn,
    /// Frame exceeds the configured maximum frame length.
    TooLarge,
    /// Outbound queue has no free slot.
    QueueFull,
    /// Connection was already closed by the peer.
    Closed,
}

/// Server end of the client transport port.
///
/// All 10 methods are non-blocking; waiting is centralized in [`ServerHost::wait`].
pub trait SessionTransport {
    /// Opaque handle to a client-attached memory object.
    type Memory;

    /// Accepts the next incoming connection, if any.
    fn accept(&mut self) -> Option<Accepted>;

    /// Takes the next pending synchronous call frame for `conn` into `out`.
    fn take_call(&mut self, conn: ConnId, out: &mut [u8]) -> Option<Call<Self::Memory>>;

    /// Takes the next queued request frame for `conn` into `out`, returning its byte length.
    fn take_queued(&mut self, conn: ConnId, out: &mut [u8]) -> Option<usize>;

    /// Sends a synchronous reply frame to `conn`.
    fn reply(&mut self, conn: ConnId, frame: &[u8]) -> Result<(), TransportError>;

    /// Posts an outbound event frame to `conn`.
    fn post(&mut self, conn: ConnId, frame: &[u8]) -> Result<(), TransportError>;

    /// Cumulative number of events consumed by the client on `conn` (read cursor).
    fn events_taken(&self, conn: ConnId) -> u64;

    /// Closes `conn` from the server side.
    fn close(&mut self, conn: ConnId);

    /// Returns the next connection ended by the peer, if any.
    fn ended(&mut self) -> Option<ConnId>;

    /// Safely copies damaged pixel rows from client memory `mem` into server-private `dst`.
    ///
    /// This is the sole read boundary for untrusted client shared memory.
    fn copy_rows(
        &self,
        mem: &Self::Memory,
        src: CopySource,
        dst: &mut [u8],
        dst_stride: u32,
    ) -> Result<(), CopyFault>;

    /// Releases/unmaps a client memory-object handle.
    fn drop_memory(&mut self, mem: Self::Memory);
}

/// Identifier of a submitted stop request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct StopId(pub u64);

/// Scope of jobs targeted by a [`StopRequest`].
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StopScope {
    /// Cancel/stop all jobs owned by the target foreground session.
    FocusedJobs,
}

/// Request sent to the supervisor [`StopPort`] on short stop-key press.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct StopRequest {
    /// Peer identity of the foreground session.
    pub peer: PeerId,
    /// Scope of jobs to stop.
    pub scope: StopScope,
}

/// Why a supervisor rejected a [`StopRequest`].
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StopRejected {
    /// Peer is not known to the supervisor.
    UnknownPeer,
    /// Request was denied by policy/capability check.
    Denied,
    /// Supervisor failed to deliver the cancellation.
    Failed,
}

/// Progress reported asynchronously for a [`StopId`].
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StopProgress {
    /// Supervisor accepted the stop request.
    Accepted,
    /// Supervisor rejected the stop request.
    Rejected(StopRejected),
}

/// Report returned by [`StopPort::take_reports`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct StopReport {
    /// Identifier of the corresponding stop request.
    pub id: StopId,
    /// Outcome reported by the supervisor.
    pub progress: StopProgress,
}

/// Error returned immediately by [`StopPort::request`].
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StopError {
    /// Reserved supervisor control queue is full.
    Full,
    /// Port failed to submit the request.
    Failed,
}

/// Supervisor stop-request port.
pub trait StopPort {
    /// Submits a stop request non-blockingly using reserved control capacity.
    fn request(&mut self, req: StopRequest) -> Result<StopId, StopError>;

    /// Non-blockingly appends pending [`StopReport`]s to `out` and returns the count appended.
    fn take_reports(&mut self, out: &mut Vec<StopReport>) -> usize;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_mode_frame_period_rounds_to_nearest_ns() {
        let mode = |refresh_mhz| DisplayMode {
            width: 800,
            height: 480,
            refresh_mhz,
        };
        assert_eq!(mode(60_000).frame_period_ns(), Some(16_666_667));
        assert_eq!(mode(59_940).frame_period_ns(), Some(16_683_350));
        assert_eq!(mode(120_000).frame_period_ns(), Some(8_333_333));
        assert_eq!(mode(0).frame_period_ns(), None);
    }
}
