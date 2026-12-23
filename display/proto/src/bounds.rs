//! Frozen protocol v0 bounds and number-space constants.

/// Major version of the provisional display protocol.
pub const PROTOCOL_MAJOR: u16 = 0;

/// Maximum wire frame size in bytes on `Session` version 1, including the 8-byte header.
pub const MAX_FRAME: usize = 512;

/// Maximum wire frame size in bytes on `Session` version 2+, including the 8-byte header.
pub const MAX_FRAME_V2: usize = 8_192;

/// Maximum inline payload size in bytes for a single `Clipboard` snapshot frame.
pub const MAX_CLIPBOARD_BYTES: usize = 4_096;

/// Maximum number of MIME type tags in a `Clipboard` offer or snapshot.
pub const MAX_CLIPBOARD_TYPES: usize = 8;

/// Maximum byte length of a single `Clipboard` MIME type tag string.
pub const MAX_CLIPBOARD_TYPE_LEN: usize = 64;

/// Maximum byte length of a bounded UTF-8 string in reserved text-input / IME messages.
pub const MAX_TEXT_INPUT_BYTES: usize = 256;

/// Size of the little-endian frame header in bytes.
pub const HEADER_LEN: usize = 8;

/// Maximum number of damage rectangles in a single `Surface.Commit`.
pub const MAX_DAMAGE: usize = 16;

const _: () = assert!(MAX_DAMAGE == kosmo_types::MAX_DAMAGE_RECTS);

/// Maximum number of interface entries in `Session.Welcome`.
pub const MAX_INTERFACES: usize = 32;

/// Maximum segment nesting depth (segments may not contain segments).
pub const MAX_NESTING: usize = 1;

/// Ordinary event-queue slot capacity per session.
pub const C_E: usize = 64;

/// Request-queue slot capacity per session.
pub const C_R: usize = 64;

/// Heap bytes that decoding a frame may allocate: none.
///
/// Nothing counts allocations at run time. Instead, the `layout` step of the
/// repository's check rejects names that may allocate in the sources of this
/// crate, except in [`encode_message_vec`](crate::encode_message_vec).
pub const DECODE_MAX_HEAP_ALLOC: usize = 0;

/// Number of random byte-stream cases for deterministic fuzz testing.
pub const FUZZ_RANDOM_BYTES: usize = 10_000;

/// Number of mutated valid-frame cases for deterministic fuzz testing.
pub const FUZZ_MUTATED_FRAMES: usize = 1_000;

/// Smallest client-allocated object identifier (`1` is `Session`).
pub const CLIENT_ID_MIN: u32 = 2;

/// Largest client-allocated object identifier (`2^31 - 1`).
pub const CLIENT_ID_MAX: u32 = 0x7FFF_FFFF;

/// Smallest server-allocated object identifier (`2^31`).
pub const SERVER_ID_MIN: u32 = 0x8000_0000;

/// Largest server-allocated object identifier (`2^32 - 2`).
pub const SERVER_ID_MAX: u32 = 0xFFFF_FFFE;

/// Reserved object identifier (`2^32 - 1`).
pub const RESERVED_OBJECT_ID: u32 = 0xFFFF_FFFF;

/// First core interface identifier.
pub const CORE_INTERFACE_MIN: u16 = 0x0001;

/// Last core interface identifier.
pub const CORE_INTERFACE_MAX: u16 = 0x00FF;

/// First privileged shell-extension interface identifier.
pub const SHELL_EXTENSION_MIN: u16 = 0x0100;

/// Last privileged shell-extension interface identifier.
pub const SHELL_EXTENSION_MAX: u16 = 0x01FF;

/// Highest `NamedKey` number defined in `Keyboard` version 1.
pub const MAX_KEYBOARD_V1_NAMED_KEY: u16 = 9;

/// Highest `NamedKey` number defined in `Keyboard` version 2.
pub const MAX_KEYBOARD_V2_NAMED_KEY: u16 = 13;

/// `Seat.Capabilities` bit for keyboard input.
pub const SEAT_CAP_KEYBOARD: u32 = 1 << 0;

/// `Seat.Capabilities` bit for pointer input.
pub const SEAT_CAP_POINTER: u32 = 1 << 1;

/// `Seat.Capabilities` bit for touch input.
pub const SEAT_CAP_TOUCH: u32 = 1 << 2;

/// Valid capability bit mask for `Seat.Capabilities` (`bits 0..=2`).
pub const SEAT_CAP_VALID_MASK: u32 = SEAT_CAP_KEYBOARD | SEAT_CAP_POINTER | SEAT_CAP_TOUCH;

/// Reserved high bits in `ModSet` for v0 (`bits 14..=15` must be 0).
pub const MOD_RESERVED_MASK: u16 = 0xC000;

/// Maximum live objects tracked in a stack-allocated session object table.
pub const MAX_SESSION_OBJECTS: usize = 128;

const _: () = assert!(HEADER_LEN <= MAX_FRAME);
const _: () = assert!(MAX_FRAME.is_multiple_of(4));
const _: () = assert!(MAX_FRAME <= MAX_FRAME_V2);
const _: () = assert!(MAX_FRAME_V2.is_multiple_of(4));
const _: () = assert!(MAX_FRAME_V2 <= u16::MAX as usize);
const _: () = assert!(
    HEADER_LEN + 24 + MAX_CLIPBOARD_TYPES * (4 + MAX_CLIPBOARD_TYPE_LEN) + 4 + MAX_CLIPBOARD_BYTES
        <= MAX_FRAME_V2
);
const _: () = assert!(C_E > 0 && C_R > 0);

/// Maximum wire frame byte length permitted for a session negotiated at `session_version`.
///
/// `Session` version 1 enforces [`MAX_FRAME`] (`512` B); `Session` version 2 and above
/// permit up to [`MAX_FRAME_V2`] (`8_192` B) to carry inline `Clipboard` snapshots.
pub(crate) const fn frame_limit(session_version: u32) -> usize {
    if session_version >= 2 {
        MAX_FRAME_V2
    } else {
        MAX_FRAME
    }
}

/// Minimum session version required by the stateless encoder for `interface`.
///
/// Only `Clipboard` frames can exceed [`MAX_FRAME`] (`512` B), and `Clipboard` is only
/// bindable on `Session` version 2+, so mapping `Clipboard` to `2` and other interfaces
/// to `1` keeps stateless encoding aligned with [`frame_limit`].
pub(crate) const fn encode_session_version(interface: crate::types::InterfaceId) -> u32 {
    if matches!(interface, crate::types::InterfaceId::Clipboard) {
        2
    } else {
        1
    }
}
