//! Provisional v0 display protocol codec, bounded wire format, per-object
//! version negotiation, and wire error model for kosmo.
//!
//! - **Active core objects (`11`)**: baseline `1..=6` (`Session`, `Buffer`,
//!   `Surface`, `AppView`, `Seat`, `Keyboard`) plus compatible v2 additions
//!   `12..=16` (`Popup`, `Clipboard`, `Output`, `FrameCredit`,
//!   `PresentationFeedback`).
//! - **Reserved core slots (`6`)**: `7..=11` (`EmbeddedView`, `Pointer`,
//!   `Touch`, `TextInput`, `ImeSession` wire skeletons) and `17` (`Capture`,
//!   unbound reserved slot); never advertised in `Session.Welcome` and always
//!   replied with `CallError::Unsupported` on `Session.Bind`.
//! - **Privileged shell extension (`2` objects)**:
//!   [`InterfaceId::ShellManager`] (`0x0100`, v1/v2) and
//!   [`InterfaceId::ShellSurface`] (`0x0101`, v1/v2), wrapped via
//!   [`Request::Shell`] and [`Event::Shell`] and offered only to
//!   shell-authorized sessions.
//! - **Canonical bounded wire encoding**: 8-byte little-endian frame header,
//!   4-byte word alignment, low-word-first `u64`, zero upper bits on narrow
//!   values, zero-padded bounded segments up to nesting depth `1`, `MAX_FRAME`
//!   (`512` B) on `Session` v1 and `MAX_FRAME_V2` (`8_192` B) on `Session` v2+,
//!   and zero-heap-allocation decoding.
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
mod reserved;
mod session;
mod shell_ext;
mod types;
mod wire;

pub use bounds::{
    C_E, C_R, CLIENT_ID_MAX, CLIENT_ID_MIN, CORE_INTERFACE_MAX, CORE_INTERFACE_MIN,
    DECODE_MAX_HEAP_ALLOC, FUZZ_MUTATED_FRAMES, FUZZ_RANDOM_BYTES, HEADER_LEN, MAX_CLIPBOARD_BYTES,
    MAX_CLIPBOARD_TYPE_LEN, MAX_CLIPBOARD_TYPES, MAX_DAMAGE, MAX_FRAME, MAX_FRAME_V2,
    MAX_INTERFACES, MAX_KEYBOARD_V1_NAMED_KEY, MAX_KEYBOARD_V2_NAMED_KEY, MAX_NESTING,
    MAX_SESSION_OBJECTS, MAX_TEXT_INPUT_BYTES, MOD_RESERVED_MASK, PROTOCOL_MAJOR,
    RESERVED_OBJECT_ID, SEAT_CAP_KEYBOARD, SEAT_CAP_POINTER, SEAT_CAP_TOUCH, SEAT_CAP_VALID_MASK,
    SERVER_ID_MAX, SERVER_ID_MIN, SHELL_EXTENSION_MAX, SHELL_EXTENSION_MIN,
};
pub use codec::{
    decode_event, decode_request, decode_with_interface, decode_with_interface_and_limit,
    encode_event, encode_message, encode_request, validate_create_buffer_desc,
};
pub use error::{CallError, EncodeError, QuotaKind, ReplyStatus, ViolationReason, WireErrorCode};
pub use messages::{
    DecodedEvent, DecodedRequest, Event, Message, Request, app_view_evt, app_view_req, buffer_evt,
    buffer_req, clipboard_evt, clipboard_req, degrade_key_event_for_version, frame_credit_evt,
    frame_credit_req, keyboard_evt, keyboard_req, max_named_key_for_version, output_evt,
    output_req, popup_evt, popup_req, presentation_feedback_evt, presentation_feedback_req,
    seat_evt, seat_req, session_evt, session_req, surface_req,
};
pub use reserved::{
    RESERVED_SKELETON_MESSAGE_COUNT, RESERVED_SKELETON_OBJECT_COUNT, ReservedEvent,
    ReservedRequest, embedded_view_evt, embedded_view_req, ime_session_req, pointer_evt,
    pointer_req, text_input_evt, text_input_req, touch_evt, touch_req,
};
pub use session::{
    DispatchOutcome, ObjectEntry, ObjectTable, ServerConfig, SessionNegotiator, SessionPhase,
    SessionQuotas, SessionRole, negotiate_client_version,
};
pub use shell_ext::{
    SHELL_EXTENSION_MESSAGE_COUNT, SHELL_EXTENSION_OBJECT_COUNT, SHELL_EXTENSION_V2_MESSAGE_COUNT,
    SHELL_MANAGER_V2_VERSION, SHELL_MANAGER_VERSION, SHELL_SURFACE_V2_VERSION,
    SHELL_SURFACE_VERSION, ShellEvent, ShellLayer, ShellRequest, ShellStopOutcome, ShellStopScope,
    ShellSurfaceRole, ShellViewRole, shell_manager_evt, shell_manager_req, shell_surface_evt,
    shell_surface_req,
};
pub use types::{
    BoundedStr, ClipboardPayload, ClipboardTypeList, ClipboardTypeTag, DamageRectList,
    DeliveryPath, Direction, FormatSet, InterfaceId, InterfaceList, InterfaceOffer, ObjectId,
    OutputTransform, PointerAxis, RawDamageRect, SeatCapabilities, TextInputText,
    key_action_from_wire, key_action_to_wire, pixel_format_from_wire, pixel_format_to_wire,
};
pub use wire::{FrameHeader, WireReader, WireWriter};

/// Convenience helper encoding `message` into a newly allocated `Vec<u8>`.
///
/// The wire decoder itself performs zero heap allocations.
pub fn encode_message_vec(
    object: ObjectId,
    message: &Message,
) -> Result<alloc::vec::Vec<u8>, EncodeError> {
    let limit = bounds::frame_limit(bounds::encode_session_version(message.interface()));
    if limit > MAX_FRAME {
        let mut scratch = alloc::vec![0u8; limit];
        let len = encode_message(object, message, &mut scratch)?;
        scratch.truncate(len);
        Ok(scratch)
    } else {
        let mut scratch = [0u8; MAX_FRAME];
        let len = encode_message(object, message, &mut scratch)?;
        Ok(scratch.get(..len).unwrap_or(&[]).to_vec())
    }
}
