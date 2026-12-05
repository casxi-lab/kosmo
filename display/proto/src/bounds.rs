//! Frozen protocol v0 bounds and number-space constants.

/// Major version of the provisional display protocol.
pub const PROTOCOL_MAJOR: u16 = 0;

/// Maximum wire frame size in bytes, including the 8-byte header.
pub const MAX_FRAME: usize = 512;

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

/// Maximum heap bytes that decoding a frame may allocate.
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

/// Reserved high bits in `ModSet` for v0 (`bits 14..=15` must be 0).
pub const MOD_RESERVED_MASK: u16 = 0xC000;

/// Maximum live objects tracked in a stack-allocated session object table.
pub const MAX_SESSION_OBJECTS: usize = 128;

const _: () = assert!(HEADER_LEN <= MAX_FRAME);
const _: () = assert!(MAX_FRAME.is_multiple_of(4));
const _: () = assert!(C_E > 0 && C_R > 0);
