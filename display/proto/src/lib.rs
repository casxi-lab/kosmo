//! Provisional v0 display protocol codec, bounded wire format, per-object
//! version negotiation, and wire error model for kosmo.
//!
//! - **Core objects (`6`)**: [`InterfaceId::Session`] (`1`),
//!   [`InterfaceId::Buffer`] (`2`), [`InterfaceId::Surface`] (`3`),
//!   [`InterfaceId::AppView`] (`4`), [`InterfaceId::Seat`] (`5`), and
//!   [`InterfaceId::Keyboard`] (`6`), covering 23 core protocol messages.
//! - **Privileged shell extension (`2` objects, `11` messages)**:
//!   [`InterfaceId::ShellManager`] (`0x0100`) and
//!   [`InterfaceId::ShellSurface`] (`0x0101`), wrapped via [`Request::Shell`]
//!   and [`Event::Shell`] and offered only to shell-authorized sessions.
//! - **Canonical bounded wire encoding**: 8-byte little-endian frame header,
//!   4-byte word alignment, low-word-first `u64`, zero upper bits on narrow
//!   values, zero-padded bounded segments up to nesting depth `1`, and
//!   zero-heap-allocation decoding.
//! - **Per-object version negotiation**: protocol major version `0` with
//!   `Session` version negotiated at `Hello`/`Welcome` and object versions
//!   pinned at creation time (`Bind` and create calls) in [`ObjectTable`].
//! - **Wire errors**: 6 Class A synchronous call errors (`1..=6`) and 9 Class B
//!   protocol violations (`64..=72`).
//!
//! The crate is pure core: `no_std` with `alloc`, without unsafe code or
//! interior mutability, depending only on `kosmo-types`.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod bounds;
mod codec;
mod error;
mod messages;
mod session;
mod shell_ext;
mod types;
mod wire;

pub use bounds::{
    C_E, C_R, CLIENT_ID_MAX, CLIENT_ID_MIN, CORE_INTERFACE_MAX, CORE_INTERFACE_MIN,
    DECODE_MAX_HEAP_ALLOC, FUZZ_MUTATED_FRAMES, FUZZ_RANDOM_BYTES, HEADER_LEN, MAX_DAMAGE,
    MAX_FRAME, MAX_INTERFACES, MAX_KEYBOARD_V1_NAMED_KEY, MAX_NESTING, MAX_SESSION_OBJECTS,
    MOD_RESERVED_MASK, PROTOCOL_MAJOR, RESERVED_OBJECT_ID, SERVER_ID_MAX, SERVER_ID_MIN,
    SHELL_EXTENSION_MAX, SHELL_EXTENSION_MIN,
};
pub use codec::{
    decode_event, decode_request, decode_with_interface, encode_event, encode_message,
    encode_request, validate_create_buffer_desc,
};
pub use error::{CallError, EncodeError, QuotaKind, ReplyStatus, ViolationReason, WireErrorCode};
pub use messages::{
    DecodedEvent, DecodedRequest, Event, Message, Request, app_view_evt, app_view_req, buffer_evt,
    buffer_req, keyboard_evt, keyboard_req, seat_req, session_evt, session_req, surface_req,
};
pub use session::{
    DispatchOutcome, ObjectEntry, ObjectTable, ServerConfig, SessionNegotiator, SessionPhase,
    SessionQuotas, SessionRole, negotiate_client_version,
};
pub use shell_ext::{
    SHELL_EXTENSION_MESSAGE_COUNT, SHELL_EXTENSION_OBJECT_COUNT, SHELL_MANAGER_VERSION,
    SHELL_SURFACE_VERSION, ShellEvent, ShellLayer, ShellRequest, ShellStopOutcome, ShellStopScope,
    ShellSurfaceRole, ShellViewRole, shell_manager_evt, shell_manager_req, shell_surface_evt,
    shell_surface_req,
};
pub use types::{
    DamageRectList, DeliveryPath, Direction, FormatSet, InterfaceId, InterfaceList, InterfaceOffer,
    ObjectId, RawDamageRect, key_action_from_wire, key_action_to_wire, pixel_format_from_wire,
    pixel_format_to_wire,
};
pub use wire::{FrameHeader, WireReader, WireWriter};

/// Convenience helper encoding `message` into a newly allocated `Vec<u8>`.
///
/// The wire decoder itself performs zero heap allocations.
pub fn encode_message_vec(
    object: ObjectId,
    message: &Message,
) -> Result<alloc::vec::Vec<u8>, EncodeError> {
    let mut scratch = [0u8; MAX_FRAME];
    let len = encode_message(object, message, &mut scratch)?;
    Ok(scratch.get(..len).unwrap_or(&[]).to_vec())
}
