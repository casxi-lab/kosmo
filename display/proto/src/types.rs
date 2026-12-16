//! Protocol object identifiers, interface registry, and shared wire helpers.

use kosmo_types::{BufferDesc, Damage, DamageRect, KeyAction, PixelFormat};

use crate::bounds::{
    CLIENT_ID_MAX, CLIENT_ID_MIN, CORE_INTERFACE_MAX, MAX_CLIPBOARD_BYTES, MAX_CLIPBOARD_TYPE_LEN,
    MAX_CLIPBOARD_TYPES, MAX_DAMAGE, MAX_INTERFACES, MAX_TEXT_INPUT_BYTES, SEAT_CAP_KEYBOARD,
    SEAT_CAP_POINTER, SEAT_CAP_TOUCH, SEAT_CAP_VALID_MASK, SHELL_EXTENSION_MAX,
    SHELL_EXTENSION_MIN,
};
use crate::error::ViolationReason;

/// A non-zero protocol object identifier (`u32`).
///
/// `0` means no object and is rejected on construction; `1` is the `Session`
/// itself; `[2, 2^31)` is for client-created objects.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ObjectId(u32);

impl ObjectId {
    /// The session object identifier (`1`), created automatically with the connection.
    pub const SESSION: ObjectId = ObjectId(1);

    /// Wraps a raw `u32` object identifier, rejecting `0` as [`ViolationReason::OutOfRange`].
    pub const fn new(raw: u32) -> Result<ObjectId, ViolationReason> {
        if raw == 0 {
            Err(ViolationReason::OutOfRange)
        } else {
            Ok(ObjectId(raw))
        }
    }

    /// Returns the raw `u32` wire value.
    pub const fn get(self) -> u32 {
        self.0
    }

    /// Whether this identifier lies in the client-allocated range `[2, 2^31)`.
    pub const fn is_client_range(self) -> bool {
        self.0 >= CLIENT_ID_MIN && self.0 <= CLIENT_ID_MAX
    }
}

/// Protocol v0 interfaces: 11 active core interfaces (`1..=6` and `12..=16`),
/// 6 reserved core slots (`7..=11` and `17`), and 2 privileged shell-extension
/// interfaces (`0x0100..=0x0101`).
///
/// Reserved core slots (`7..=11` and `17`) are never advertised in
/// `Session.Welcome` and always reply `CallError::Unsupported` on `Session.Bind`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u16)]
pub enum InterfaceId {
    /// Interface `1`: session lifecycle, binding, object creation, ping/pong, violations.
    Session = 1,
    /// Interface `2`: client pixel buffer lifecycle.
    Buffer = 2,
    /// Interface `3`: surface content commits and lifecycle.
    Surface = 3,
    /// Interface `4`: application role of a surface (and v2 dialogs).
    AppView = 4,
    /// Interface `5`: logical input seat.
    Seat = 5,
    /// Interface `6`: keyboard focus and key events.
    Keyboard = 6,
    /// Interface `7` (reserved): embedded surface slot skeleton.
    EmbeddedView = 7,
    /// Interface `8` (reserved): pointer input skeleton.
    Pointer = 8,
    /// Interface `9` (reserved): touch input skeleton.
    Touch = 9,
    /// Interface `10` (reserved): text input skeleton.
    TextInput = 10,
    /// Interface `11` (reserved): input method session skeleton.
    ImeSession = 11,
    /// Interface `12`: anchored popup surface role.
    Popup = 12,
    /// Interface `13`: eager-snapshot clipboard service.
    Clipboard = 13,
    /// Interface `14`: logical display output geometry and mode updates.
    Output = 14,
    /// Interface `15`: frame pacing credit signal.
    FrameCredit = 15,
    /// Interface `16`: one-shot per-commit presentation feedback.
    PresentationFeedback = 16,
    /// Interface `17` (reserved): screen capture slot (unbound in v0).
    Capture = 17,
    /// Interface `0x0100` (`256`): privileged shell manager global.
    ShellManager = 0x0100,
    /// Interface `0x0101` (`257`): privileged shell surface role.
    ShellSurface = 0x0101,
}

impl InterfaceId {
    /// The 6 baseline v1 core interfaces (`1..=6`) in wire number order.
    pub const ALL: [InterfaceId; 6] = [
        InterfaceId::Session,
        InterfaceId::Buffer,
        InterfaceId::Surface,
        InterfaceId::AppView,
        InterfaceId::Seat,
        InterfaceId::Keyboard,
    ];

    /// The 5 active v2 core interfaces added at `12..=16` in wire number order.
    pub const V2_NEW_CORE: [InterfaceId; 5] = [
        InterfaceId::Popup,
        InterfaceId::Clipboard,
        InterfaceId::Output,
        InterfaceId::FrameCredit,
        InterfaceId::PresentationFeedback,
    ];

    /// All 11 active core interfaces (`1..=6`, `12..=16`) in wire number order.
    pub const ACTIVE_CORE_V2: [InterfaceId; 11] = [
        InterfaceId::Session,
        InterfaceId::Buffer,
        InterfaceId::Surface,
        InterfaceId::AppView,
        InterfaceId::Seat,
        InterfaceId::Keyboard,
        InterfaceId::Popup,
        InterfaceId::Clipboard,
        InterfaceId::Output,
        InterfaceId::FrameCredit,
        InterfaceId::PresentationFeedback,
    ];

    /// All 6 reserved core slots (`7..=11` and `17`) in wire number order.
    pub const RESERVED_CORE: [InterfaceId; 6] = [
        InterfaceId::EmbeddedView,
        InterfaceId::Pointer,
        InterfaceId::Touch,
        InterfaceId::TextInput,
        InterfaceId::ImeSession,
        InterfaceId::Capture,
    ];

    /// All 2 privileged shell-extension interfaces in wire number order.
    pub const SHELL_EXTENSION_ALL: [InterfaceId; 2] =
        [InterfaceId::ShellManager, InterfaceId::ShellSurface];

    /// The 8 baseline v1 defined interfaces (6 core + 2 shell extension) in ascending order.
    pub const ALL_DEFINED: [InterfaceId; 8] = [
        InterfaceId::Session,
        InterfaceId::Buffer,
        InterfaceId::Surface,
        InterfaceId::AppView,
        InterfaceId::Seat,
        InterfaceId::Keyboard,
        InterfaceId::ShellManager,
        InterfaceId::ShellSurface,
    ];

    /// All 19 v0 interfaces (11 active core + 6 reserved core + 2 shell extension) in ascending
    /// wire number order.
    pub const ALL_V0: [InterfaceId; 19] = [
        InterfaceId::Session,
        InterfaceId::Buffer,
        InterfaceId::Surface,
        InterfaceId::AppView,
        InterfaceId::Seat,
        InterfaceId::Keyboard,
        InterfaceId::EmbeddedView,
        InterfaceId::Pointer,
        InterfaceId::Touch,
        InterfaceId::TextInput,
        InterfaceId::ImeSession,
        InterfaceId::Popup,
        InterfaceId::Clipboard,
        InterfaceId::Output,
        InterfaceId::FrameCredit,
        InterfaceId::PresentationFeedback,
        InterfaceId::Capture,
        InterfaceId::ShellManager,
        InterfaceId::ShellSurface,
    ];

    /// Numeric interface identifier.
    pub const fn number(self) -> u16 {
        self as u16
    }

    /// Whether this interface belongs to the core v0 range (`1..=0x00FF`).
    pub const fn is_core(self) -> bool {
        self.number() <= CORE_INTERFACE_MAX
    }

    /// Whether this interface belongs to the privileged shell-extension range (`0x0100..=0x01FF`).
    pub const fn is_extension(self) -> bool {
        Self::is_shell_extension(self.number())
    }

    /// Whether this interface is a reserved core slot (`7..=11` or `17`).
    pub const fn is_reserved(self) -> bool {
        Self::is_reserved_core_slot(self.number())
    }

    /// Decodes a core v0 interface identifier (`1..=17`) only.
    pub const fn from_core_raw(raw: u16) -> Result<InterfaceId, ViolationReason> {
        match raw {
            1 => Ok(InterfaceId::Session),
            2 => Ok(InterfaceId::Buffer),
            3 => Ok(InterfaceId::Surface),
            4 => Ok(InterfaceId::AppView),
            5 => Ok(InterfaceId::Seat),
            6 => Ok(InterfaceId::Keyboard),
            7 => Ok(InterfaceId::EmbeddedView),
            8 => Ok(InterfaceId::Pointer),
            9 => Ok(InterfaceId::Touch),
            10 => Ok(InterfaceId::TextInput),
            11 => Ok(InterfaceId::ImeSession),
            12 => Ok(InterfaceId::Popup),
            13 => Ok(InterfaceId::Clipboard),
            14 => Ok(InterfaceId::Output),
            15 => Ok(InterfaceId::FrameCredit),
            16 => Ok(InterfaceId::PresentationFeedback),
            17 => Ok(InterfaceId::Capture),
            _ => Err(ViolationReason::OutOfRange),
        }
    }

    /// Decodes any v0 interface identifier (`1..=17`, `0x0100`, `0x0101`), including reserved slots.
    pub const fn from_raw(raw: u16) -> Result<InterfaceId, ViolationReason> {
        match raw {
            0x0100 => Ok(InterfaceId::ShellManager),
            0x0101 => Ok(InterfaceId::ShellSurface),
            _ => Self::from_core_raw(raw),
        }
    }

    /// Decodes an active offerable interface identifier (`1..=6`, `12..=16`, `0x0100`, `0x0101`),
    /// rejecting reserved core slots (`7..=11`, `17`) and unassigned codes with `OutOfRange`.
    pub const fn from_active_raw(raw: u16) -> Result<InterfaceId, ViolationReason> {
        match Self::from_raw(raw) {
            Ok(iface) if !iface.is_reserved() => Ok(iface),
            _ => Err(ViolationReason::OutOfRange),
        }
    }

    /// Whether `raw` is a reserved core slot (`7..=11` or `17`).
    pub const fn is_reserved_core_slot(raw: u16) -> bool {
        (raw >= 7 && raw <= 11) || raw == 17
    }

    /// Whether `raw` lies in the privileged shell-extension range `0x0100..=0x01FF`.
    pub const fn is_shell_extension(raw: u16) -> bool {
        raw >= SHELL_EXTENSION_MIN && raw <= SHELL_EXTENSION_MAX
    }
}

/// Direction of a protocol message on the wire.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Direction {
    /// Client to server.
    Request,
    /// Server to client.
    Event,
}

/// Delivery path of a protocol message.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DeliveryPath {
    /// Synchronous client-to-server call carrying `queued_before: u64`.
    Call,
    /// Client-to-server request sent on the bounded request queue.
    Queued,
    /// Synchronous server-to-client reply to a call.
    Reply,
    /// Ordinary server-to-client event on the bounded event queue.
    Event,
    /// Must-deliver server-to-client event using the reserved event slots.
    EventReserved,
}

/// An `(interface, version)` pair offered in `Session.Welcome`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct InterfaceOffer {
    /// Offered interface identifier (core `1..=6`, v2 core `12..=16` on `Session` v2+,
    /// or `0x0100` for shell sessions).
    pub interface: InterfaceId,
    /// Highest version supported by the server for this session (`>= 1`).
    pub version: u32,
}

impl InterfaceOffer {
    /// Builds an offer, rejecting `version == 0` as [`ViolationReason::OutOfRange`].
    pub const fn new(
        interface: InterfaceId,
        version: u32,
    ) -> Result<InterfaceOffer, ViolationReason> {
        if version == 0 {
            Err(ViolationReason::OutOfRange)
        } else {
            Ok(InterfaceOffer { interface, version })
        }
    }
}

const UNUSED_OFFER: InterfaceOffer = InterfaceOffer {
    interface: InterfaceId::Session,
    version: 1,
};

/// Fixed-capacity inline list of offered interfaces in `Session.Welcome` (`<= MAX_INTERFACES`).
#[derive(Clone, Copy, Debug)]
pub struct InterfaceList {
    items: [InterfaceOffer; MAX_INTERFACES],
    len: usize,
}

impl InterfaceList {
    /// Empty interface list.
    pub const fn new() -> InterfaceList {
        InterfaceList {
            items: [UNUSED_OFFER; MAX_INTERFACES],
            len: 0,
        }
    }

    /// Appends an offer if space remains (`<= MAX_INTERFACES`).
    pub fn push(&mut self, offer: InterfaceOffer) -> Result<(), ViolationReason> {
        if self.len >= MAX_INTERFACES {
            return Err(ViolationReason::TooLong);
        }
        if let Some(slot) = self.items.get_mut(self.len) {
            *slot = offer;
            self.len += 1;
            Ok(())
        } else {
            Err(ViolationReason::TooLong)
        }
    }

    /// Slice of valid interface offers.
    pub fn as_slice(&self) -> &[InterfaceOffer] {
        self.items.get(..self.len).unwrap_or(&[])
    }

    /// Number of entries.
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Whether the list is empty.
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Looks up the offered version of `interface`, if listed.
    pub fn version_of(&self, interface: InterfaceId) -> Option<u32> {
        self.as_slice()
            .iter()
            .find(|offer| offer.interface == interface)
            .map(|offer| offer.version)
    }
}

impl Default for InterfaceList {
    fn default() -> InterfaceList {
        InterfaceList::new()
    }
}

impl PartialEq for InterfaceList {
    fn eq(&self, other: &Self) -> bool {
        self.as_slice() == other.as_slice()
    }
}

impl Eq for InterfaceList {}

impl core::hash::Hash for InterfaceList {
    fn hash<H: core::hash::Hasher>(&self, state: &mut H) {
        self.as_slice().hash(state);
    }
}

/// Bitset of accepted [`PixelFormat`] codes carried in `Session.Welcome.formats`.
///
/// Bit `k` (`1 <= k <= 4`) corresponds to pixel format wire code `k`. All other
/// bits are reserved and must be `0`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct FormatSet(u32);

impl FormatSet {
    const VALID_MASK: u32 = (1 << 1) | (1 << 2) | (1 << 3) | (1 << 4);

    /// Empty format set.
    pub const EMPTY: FormatSet = FormatSet(0);

    /// Format set containing all four v0 pixel formats.
    pub const ALL: FormatSet = FormatSet(Self::VALID_MASK);

    /// Builds a `FormatSet` from raw wire bits, rejecting reserved bits (`OutOfRange`).
    pub const fn from_bits_checked(bits: u32) -> Result<FormatSet, ViolationReason> {
        if bits & !Self::VALID_MASK != 0 {
            Err(ViolationReason::OutOfRange)
        } else {
            Ok(FormatSet(bits))
        }
    }

    /// Raw `u32` bitmask.
    pub const fn bits(self) -> u32 {
        self.0
    }

    /// Inserts `format` into the set.
    pub const fn with(self, format: PixelFormat) -> FormatSet {
        FormatSet(self.0 | (1 << pixel_format_to_wire(format)))
    }

    /// Whether `format` is accepted by this set.
    pub const fn contains(self, format: PixelFormat) -> bool {
        (self.0 & (1 << pixel_format_to_wire(format))) != 0
    }
}

/// Wire rectangle in `Surface.Commit.damage`, in buffer pixel coordinates.
///
/// Rectangles with zero width or height are valid on the wire and dropped when
/// applied to [`Damage`] via [`RawDamageRect::apply_to`] or
/// [`DamageRectList::to_damage`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RawDamageRect {
    /// Leftmost pixel column.
    pub x: u32,
    /// Topmost pixel row.
    pub y: u32,
    /// Rectangle width in pixels.
    pub width: u32,
    /// Rectangle height in pixels.
    pub height: u32,
}

impl RawDamageRect {
    /// Constructs a raw damage rectangle.
    pub const fn new(x: u32, y: u32, width: u32, height: u32) -> RawDamageRect {
        RawDamageRect {
            x,
            y,
            width,
            height,
        }
    }

    /// Converts to `kosmo_types::DamageRect`, returning `None` if width or height is `0`.
    pub const fn to_damage_rect(self) -> Option<DamageRect> {
        DamageRect::new(self.x, self.y, self.width, self.height)
    }

    /// Adds this rectangle to `damage`, dropping empty rectangles and clipping to the buffer.
    pub fn apply_to(self, damage: &mut Damage) {
        damage.add(self.x, self.y, self.width, self.height);
    }
}

impl From<DamageRect> for RawDamageRect {
    fn from(rect: DamageRect) -> RawDamageRect {
        RawDamageRect {
            x: rect.x(),
            y: rect.y(),
            width: rect.width(),
            height: rect.height(),
        }
    }
}

const UNUSED_RECT: RawDamageRect = RawDamageRect::new(0, 0, 0, 0);

/// Fixed-capacity inline damage rectangle array in `Surface.Commit` (`<= MAX_DAMAGE`).
#[derive(Clone, Copy, Debug)]
pub struct DamageRectList {
    rects: [RawDamageRect; MAX_DAMAGE],
    len: usize,
}

impl DamageRectList {
    /// Empty damage list (`0` rectangles, valid for `Surface.Commit`).
    pub const fn new() -> DamageRectList {
        DamageRectList {
            rects: [UNUSED_RECT; MAX_DAMAGE],
            len: 0,
        }
    }

    /// Appends a rectangle (`<= MAX_DAMAGE`).
    pub fn push(&mut self, rect: RawDamageRect) -> Result<(), ViolationReason> {
        if self.len >= MAX_DAMAGE {
            return Err(ViolationReason::TooLong);
        }
        if let Some(slot) = self.rects.get_mut(self.len) {
            *slot = rect;
            self.len += 1;
            Ok(())
        } else {
            Err(ViolationReason::TooLong)
        }
    }

    /// Slice of damage rectangles.
    pub fn as_slice(&self) -> &[RawDamageRect] {
        self.rects.get(..self.len).unwrap_or(&[])
    }

    /// Number of rectangles.
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Whether the damage list is empty.
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Materializes the rectangles into a clipped [`Damage`] for `buffer`.
    pub fn to_damage(&self, buffer: BufferDesc) -> Damage {
        let mut damage = Damage::new(buffer);
        for rect in self.as_slice() {
            rect.apply_to(&mut damage);
        }
        damage
    }
}

impl Default for DamageRectList {
    fn default() -> DamageRectList {
        DamageRectList::new()
    }
}

impl PartialEq for DamageRectList {
    fn eq(&self, other: &Self) -> bool {
        self.as_slice() == other.as_slice()
    }
}

impl Eq for DamageRectList {}

impl core::hash::Hash for DamageRectList {
    fn hash<H: core::hash::Hasher>(&self, state: &mut H) {
        self.as_slice().hash(state);
    }
}

/// Wire discriminant for [`PixelFormat`] (`1..=4`).
pub const fn pixel_format_to_wire(format: PixelFormat) -> u16 {
    match format {
        PixelFormat::Rgba8Premul => 1,
        PixelFormat::Xrgb8888 => 2,
        PixelFormat::Rgb565 => 3,
        PixelFormat::Argb8888Premul => 4,
        _ => 0,
    }
}

/// Decodes a wire pixel format code (`1..=4`), rejecting all others with [`ViolationReason::OutOfRange`].
pub const fn pixel_format_from_wire(code: u16) -> Result<PixelFormat, ViolationReason> {
    match code {
        1 => Ok(PixelFormat::Rgba8Premul),
        2 => Ok(PixelFormat::Xrgb8888),
        3 => Ok(PixelFormat::Rgb565),
        4 => Ok(PixelFormat::Argb8888Premul),
        _ => Err(ViolationReason::OutOfRange),
    }
}

/// Wire discriminant for [`KeyAction`] (`0..=3`).
pub const fn key_action_to_wire(action: KeyAction) -> u8 {
    match action {
        KeyAction::Press => 0,
        KeyAction::Release => 1,
        KeyAction::Repeat => 2,
        KeyAction::LongPress => 3,
        _ => u8::MAX,
    }
}

/// Decodes a wire key action code (`0..=3`), rejecting all others with [`ViolationReason::OutOfRange`].
pub const fn key_action_from_wire(code: u8) -> Result<KeyAction, ViolationReason> {
    match code {
        0 => Ok(KeyAction::Press),
        1 => Ok(KeyAction::Release),
        2 => Ok(KeyAction::Repeat),
        3 => Ok(KeyAction::LongPress),
        _ => Err(ViolationReason::OutOfRange),
    }
}

/// Logical output rotation transform (`0..=3`) carried by `Output.Geometry`
/// and `ShellManager.AddLogicalOutput`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum OutputTransform {
    /// Upright (`0` degrees).
    Normal = 0,
    /// Rotated `90` degrees clockwise.
    Rotate90 = 1,
    /// Rotated `180` degrees.
    Rotate180 = 2,
    /// Rotated `270` degrees clockwise.
    Rotate270 = 3,
}

impl OutputTransform {
    /// Wire code (`0..=3`).
    pub const fn to_wire(self) -> u8 {
        self as u8
    }

    /// Decodes a wire transform code (`0..=3`), rejecting all others with [`ViolationReason::OutOfRange`].
    pub const fn from_wire(code: u8) -> Result<Self, ViolationReason> {
        match code {
            0 => Ok(Self::Normal),
            1 => Ok(Self::Rotate90),
            2 => Ok(Self::Rotate180),
            3 => Ok(Self::Rotate270),
            _ => Err(ViolationReason::OutOfRange),
        }
    }
}

/// Scroll axis (`0..=1`) carried by the reserved `Pointer.Axis` skeleton event.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum PointerAxis {
    /// Vertical scroll axis (`0`).
    Vertical = 0,
    /// Horizontal scroll axis (`1`).
    Horizontal = 1,
}

impl PointerAxis {
    /// Wire code (`0..=1`).
    pub const fn to_wire(self) -> u8 {
        self as u8
    }

    /// Decodes a wire axis code (`0..=1`), rejecting all others with [`ViolationReason::OutOfRange`].
    pub const fn from_wire(code: u8) -> Result<Self, ViolationReason> {
        match code {
            0 => Ok(Self::Vertical),
            1 => Ok(Self::Horizontal),
            _ => Err(ViolationReason::OutOfRange),
        }
    }
}

/// Capability bitset carried in `Seat.Capabilities` (`bits 0..=2` valid, higher bits reserved).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct SeatCapabilities(u32);

impl SeatCapabilities {
    /// Empty capability set.
    pub const EMPTY: SeatCapabilities = SeatCapabilities(0);
    /// Keyboard capability bit (`1`).
    pub const KEYBOARD: SeatCapabilities = SeatCapabilities(SEAT_CAP_KEYBOARD);
    /// Pointer capability bit (`2`).
    pub const POINTER: SeatCapabilities = SeatCapabilities(SEAT_CAP_POINTER);
    /// Touch capability bit (`4`).
    pub const TOUCH: SeatCapabilities = SeatCapabilities(SEAT_CAP_TOUCH);

    /// Constructs a capability set from raw wire bits, rejecting reserved bits (`OutOfRange`).
    pub const fn from_bits_checked(bits: u32) -> Result<Self, ViolationReason> {
        if bits & !SEAT_CAP_VALID_MASK != 0 {
            Err(ViolationReason::OutOfRange)
        } else {
            Ok(SeatCapabilities(bits))
        }
    }

    /// Raw `u32` wire bitmask.
    pub const fn bits(self) -> u32 {
        self.0
    }

    /// Combines two capability sets.
    pub const fn with(self, other: SeatCapabilities) -> SeatCapabilities {
        SeatCapabilities(self.0 | other.0)
    }

    /// Whether the keyboard bit is set.
    pub const fn has_keyboard(self) -> bool {
        (self.0 & SEAT_CAP_KEYBOARD) != 0
    }

    /// Whether the pointer bit is set.
    pub const fn has_pointer(self) -> bool {
        (self.0 & SEAT_CAP_POINTER) != 0
    }

    /// Whether the touch bit is set.
    pub const fn has_touch(self) -> bool {
        (self.0 & SEAT_CAP_TOUCH) != 0
    }
}

/// Fixed-capacity stack-allocated UTF-8 string without interior NUL bytes (`Copy`, zero-alloc).
#[derive(Clone, Copy)]
pub struct BoundedStr<const MAX: usize> {
    bytes: [u8; MAX],
    len: usize,
}

impl<const MAX: usize> BoundedStr<MAX> {
    /// Empty bounded string.
    pub const EMPTY: Self = Self {
        bytes: [0u8; MAX],
        len: 0,
    };

    /// Constructs a bounded string from `text`, rejecting lengths `> MAX` with `TooLong`
    /// and interior NUL bytes with `OutOfRange`.
    pub fn from_str_checked(text: &str) -> Result<Self, ViolationReason> {
        Self::from_utf8_bytes(text.as_bytes())
    }

    /// Constructs a bounded string from raw UTF-8 bytes without interior NUL bytes.
    pub fn from_utf8_bytes(raw: &[u8]) -> Result<Self, ViolationReason> {
        if raw.len() > MAX {
            return Err(ViolationReason::TooLong);
        }
        if raw.contains(&0) {
            return Err(ViolationReason::OutOfRange);
        }
        if core::str::from_utf8(raw).is_err() {
            return Err(ViolationReason::OutOfRange);
        }
        let mut bytes = [0u8; MAX];
        if let Some(dst) = bytes.get_mut(..raw.len()) {
            dst.copy_from_slice(raw);
        }
        Ok(Self {
            bytes,
            len: raw.len(),
        })
    }

    /// Valid UTF-8 byte slice.
    pub fn as_bytes(&self) -> &[u8] {
        self.bytes.get(..self.len).unwrap_or(&[])
    }

    /// Valid UTF-8 string slice.
    pub fn as_str(&self) -> &str {
        core::str::from_utf8(self.as_bytes()).unwrap_or("")
    }

    /// Byte length.
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Whether empty.
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl<const MAX: usize> Default for BoundedStr<MAX> {
    fn default() -> Self {
        Self::EMPTY
    }
}

impl<const MAX: usize> PartialEq for BoundedStr<MAX> {
    fn eq(&self, other: &Self) -> bool {
        self.as_bytes() == other.as_bytes()
    }
}

impl<const MAX: usize> Eq for BoundedStr<MAX> {}

impl<const MAX: usize> core::hash::Hash for BoundedStr<MAX> {
    fn hash<H: core::hash::Hasher>(&self, state: &mut H) {
        self.as_bytes().hash(state);
    }
}

impl<const MAX: usize> core::fmt::Debug for BoundedStr<MAX> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        core::fmt::Debug::fmt(self.as_str(), f)
    }
}

/// Bounded clipboard MIME type tag (`<= MAX_CLIPBOARD_TYPE_LEN = 64` bytes, non-empty on wire).
pub type ClipboardTypeTag = BoundedStr<MAX_CLIPBOARD_TYPE_LEN>;

/// Bounded UTF-8 text segment for reserved text-input / IME skeletons (`<= 256` bytes).
pub type TextInputText = BoundedStr<MAX_TEXT_INPUT_BYTES>;

/// Fixed-capacity inline list of clipboard MIME type tags (`<= MAX_CLIPBOARD_TYPES = 8`).
#[derive(Clone, Copy, Debug)]
pub struct ClipboardTypeList {
    items: [ClipboardTypeTag; MAX_CLIPBOARD_TYPES],
    len: usize,
}

impl ClipboardTypeList {
    /// Empty MIME type list.
    pub const fn new() -> Self {
        Self {
            items: [ClipboardTypeTag::EMPTY; MAX_CLIPBOARD_TYPES],
            len: 0,
        }
    }

    /// Appends a non-empty MIME type tag (`<= MAX_CLIPBOARD_TYPES`).
    pub fn push(&mut self, tag: ClipboardTypeTag) -> Result<(), ViolationReason> {
        if tag.is_empty() {
            return Err(ViolationReason::OutOfRange);
        }
        let slot = self
            .items
            .get_mut(self.len)
            .ok_or(ViolationReason::TooLong)?;
        *slot = tag;
        self.len += 1;
        Ok(())
    }

    /// Slice of MIME type tags.
    pub fn as_slice(&self) -> &[ClipboardTypeTag] {
        self.items.get(..self.len).unwrap_or(&[])
    }

    /// Number of MIME type tags.
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Whether empty.
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl Default for ClipboardTypeList {
    fn default() -> Self {
        Self::new()
    }
}

impl PartialEq for ClipboardTypeList {
    fn eq(&self, other: &Self) -> bool {
        self.as_slice() == other.as_slice()
    }
}

impl Eq for ClipboardTypeList {}

impl core::hash::Hash for ClipboardTypeList {
    fn hash<H: core::hash::Hasher>(&self, state: &mut H) {
        self.as_slice().hash(state);
    }
}

/// Fixed-capacity inline clipboard snapshot payload (`<= MAX_CLIPBOARD_BYTES = 4_096` bytes).
#[derive(Clone, Copy)]
pub struct ClipboardPayload {
    bytes: [u8; MAX_CLIPBOARD_BYTES],
    len: usize,
}

impl ClipboardPayload {
    /// Empty clipboard payload (`0` bytes).
    pub const EMPTY: Self = Self {
        bytes: [0u8; MAX_CLIPBOARD_BYTES],
        len: 0,
    };

    /// Copies `raw` into a stack-allocated inline payload, rejecting `raw.len() > MAX_CLIPBOARD_BYTES`.
    pub fn from_slice(raw: &[u8]) -> Result<Self, ViolationReason> {
        if raw.len() > MAX_CLIPBOARD_BYTES {
            return Err(ViolationReason::TooLong);
        }
        let mut bytes = [0u8; MAX_CLIPBOARD_BYTES];
        if let Some(dst) = bytes.get_mut(..raw.len()) {
            dst.copy_from_slice(raw);
        }
        Ok(Self {
            bytes,
            len: raw.len(),
        })
    }

    /// Payload byte slice.
    pub fn as_slice(&self) -> &[u8] {
        self.bytes.get(..self.len).unwrap_or(&[])
    }

    /// Payload byte length.
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Whether empty.
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl Default for ClipboardPayload {
    fn default() -> Self {
        Self::EMPTY
    }
}

impl PartialEq for ClipboardPayload {
    fn eq(&self, other: &Self) -> bool {
        self.as_slice() == other.as_slice()
    }
}

impl Eq for ClipboardPayload {}

impl core::hash::Hash for ClipboardPayload {
    fn hash<H: core::hash::Hasher>(&self, state: &mut H) {
        self.as_slice().hash(state);
    }
}

impl core::fmt::Debug for ClipboardPayload {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("ClipboardPayload")
            .field("len", &self.len)
            .finish()
    }
}
