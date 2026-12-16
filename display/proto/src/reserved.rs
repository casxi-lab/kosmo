//! Wire message skeletons for the 5 reserved core slots (`7..=11`:
//! `EmbeddedView`, `Pointer`, `Touch`, `TextInput`, and `ImeSession`).
//!
//! These interfaces are not offered in `Session.Welcome` and always reply
//! `CallError::Unsupported` on `Session.Bind` in v0. Their 28 wire message
//! skeletons (15 client requests and 13 server events) are defined here so
//! their canonical bounded wire layout is covered by codec round-trip and
//! zero-allocation fuzz tests ahead of future activation.

use kosmo_types::Epoch;

use crate::bounds::MAX_TEXT_INPUT_BYTES;
use crate::error::{EncodeError, ViolationReason};
use crate::types::{DeliveryPath, InterfaceId, ObjectId, PointerAxis, TextInputText};
use crate::wire::{WireReader, WireWriter};

/// Number of reserved core interfaces with wire message skeletons (`7..=11`).
pub const RESERVED_SKELETON_OBJECT_COUNT: usize = 5;

/// Total number of reserved skeleton wire messages (`15` requests + `13` events).
pub const RESERVED_SKELETON_MESSAGE_COUNT: usize = 28;

/// Request opcodes for reserved [`InterfaceId::EmbeddedView`] (`7`, `0..=2`).
pub mod embedded_view_req {
    pub const ATTACH_SLOT: u16 = 0;
    pub const SET_BOUNDS: u16 = 1;
    pub const DESTROY: u16 = 2;
}

/// Event opcodes for reserved [`InterfaceId::EmbeddedView`] (`7`, `0`).
pub mod embedded_view_evt {
    pub const SLOT_REVOKED: u16 = 0;
}

/// Request opcodes for reserved [`InterfaceId::Pointer`] (`8`, `0`).
pub mod pointer_req {
    pub const DESTROY: u16 = 0;
}

/// Event opcodes for reserved [`InterfaceId::Pointer`] (`8`, `0..=4`).
pub mod pointer_evt {
    pub const ENTER: u16 = 0;
    pub const LEAVE: u16 = 1;
    pub const MOTION: u16 = 2;
    pub const BUTTON: u16 = 3;
    pub const AXIS: u16 = 4;
}

/// Request opcodes for reserved [`InterfaceId::Touch`] (`9`, `0`).
pub mod touch_req {
    pub const DESTROY: u16 = 0;
}

/// Event opcodes for reserved [`InterfaceId::Touch`] (`9`, `0..=4`).
pub mod touch_evt {
    pub const DOWN: u16 = 0;
    pub const UP: u16 = 1;
    pub const MOTION: u16 = 2;
    pub const FRAME: u16 = 3;
    pub const CANCEL: u16 = 4;
}

/// Request opcodes for reserved [`InterfaceId::TextInput`] (`10`, `0..=4`).
pub mod text_input_req {
    pub const ENABLE: u16 = 0;
    pub const DISABLE: u16 = 1;
    pub const SET_SURROUNDING_TEXT: u16 = 2;
    pub const COMMIT_STATE: u16 = 3;
    pub const DESTROY: u16 = 4;
}

/// Event opcodes for reserved [`InterfaceId::TextInput`] (`10`, `0..=1`).
pub mod text_input_evt {
    pub const PREEDIT: u16 = 0;
    pub const COMMIT_STRING: u16 = 1;
}

/// Request opcodes for reserved [`InterfaceId::ImeSession`] (`11`, `0..=4`).
pub mod ime_session_req {
    pub const ACTIVATE: u16 = 0;
    pub const COMMIT: u16 = 1;
    pub const PREEDIT: u16 = 2;
    pub const DEACTIVATE: u16 = 3;
    pub const DESTROY: u16 = 4;
}

/// All 15 client-to-server skeleton requests across reserved core interfaces `7..=11`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(
    clippy::large_enum_variant,
    reason = "inline bounded text keeps ReservedRequest Copy and zero-allocation"
)]
pub enum ReservedRequest {
    EmbeddedViewAttachSlot {
        queued_before: u64,
        slot_token: u64,
        surface: ObjectId,
    },
    EmbeddedViewSetBounds {
        x: u32,
        y: u32,
        width: u32,
        height: u32,
    },
    EmbeddedViewDestroy,
    PointerDestroy,
    TouchDestroy,
    TextInputEnable {
        surface: ObjectId,
    },
    TextInputDisable,
    TextInputSetSurroundingText {
        text: TextInputText,
        cursor: u32,
        anchor: u32,
    },
    TextInputCommitState {
        serial: u32,
    },
    TextInputDestroy,
    ImeSessionActivate {
        queued_before: u64,
        surface: ObjectId,
    },
    ImeSessionCommit {
        text: TextInputText,
    },
    ImeSessionPreedit {
        text: TextInputText,
        cursor_begin: u32,
        cursor_end: u32,
    },
    ImeSessionDeactivate,
    ImeSessionDestroy,
}

impl ReservedRequest {
    /// Target reserved interface for this request.
    pub const fn interface(&self) -> InterfaceId {
        match self {
            Self::EmbeddedViewAttachSlot { .. }
            | Self::EmbeddedViewSetBounds { .. }
            | Self::EmbeddedViewDestroy => InterfaceId::EmbeddedView,
            Self::PointerDestroy => InterfaceId::Pointer,
            Self::TouchDestroy => InterfaceId::Touch,
            Self::TextInputEnable { .. }
            | Self::TextInputDisable
            | Self::TextInputSetSurroundingText { .. }
            | Self::TextInputCommitState { .. }
            | Self::TextInputDestroy => InterfaceId::TextInput,
            Self::ImeSessionActivate { .. }
            | Self::ImeSessionCommit { .. }
            | Self::ImeSessionPreedit { .. }
            | Self::ImeSessionDeactivate
            | Self::ImeSessionDestroy => InterfaceId::ImeSession,
        }
    }

    /// Opcode within [`Self::interface`].
    pub const fn opcode(&self) -> u16 {
        match self {
            Self::EmbeddedViewAttachSlot { .. } => embedded_view_req::ATTACH_SLOT,
            Self::EmbeddedViewSetBounds { .. } => embedded_view_req::SET_BOUNDS,
            Self::EmbeddedViewDestroy => embedded_view_req::DESTROY,
            Self::PointerDestroy => pointer_req::DESTROY,
            Self::TouchDestroy => touch_req::DESTROY,
            Self::TextInputEnable { .. } => text_input_req::ENABLE,
            Self::TextInputDisable => text_input_req::DISABLE,
            Self::TextInputSetSurroundingText { .. } => text_input_req::SET_SURROUNDING_TEXT,
            Self::TextInputCommitState { .. } => text_input_req::COMMIT_STATE,
            Self::TextInputDestroy => text_input_req::DESTROY,
            Self::ImeSessionActivate { .. } => ime_session_req::ACTIVATE,
            Self::ImeSessionCommit { .. } => ime_session_req::COMMIT,
            Self::ImeSessionPreedit { .. } => ime_session_req::PREEDIT,
            Self::ImeSessionDeactivate => ime_session_req::DEACTIVATE,
            Self::ImeSessionDestroy => ime_session_req::DESTROY,
        }
    }

    /// Delivery path (`Call` or `Queued`).
    pub const fn path(&self) -> DeliveryPath {
        match self {
            Self::EmbeddedViewAttachSlot { .. } | Self::ImeSessionActivate { .. } => {
                DeliveryPath::Call
            }
            _ => DeliveryPath::Queued,
        }
    }
}

/// All 13 server-to-client skeleton events across reserved core interfaces `7..=11`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(
    clippy::large_enum_variant,
    reason = "inline bounded text keeps ReservedEvent Copy and zero-allocation"
)]
pub enum ReservedEvent {
    EmbeddedViewSlotRevoked {
        slot_token: u64,
    },
    PointerEnter {
        surface: ObjectId,
        epoch: Epoch,
        serial: u64,
        x_fixed: i32,
        y_fixed: i32,
    },
    PointerLeave {
        surface: ObjectId,
        epoch: Epoch,
        serial: u64,
    },
    PointerMotion {
        time: u64,
        x_fixed: i32,
        y_fixed: i32,
    },
    PointerButton {
        time: u64,
        button: u32,
        pressed: bool,
    },
    PointerAxis {
        time: u64,
        axis: PointerAxis,
        value_fixed: i32,
    },
    TouchDown {
        surface: ObjectId,
        epoch: Epoch,
        time: u64,
        touch_id: u32,
        x_fixed: i32,
        y_fixed: i32,
    },
    TouchUp {
        time: u64,
        touch_id: u32,
    },
    TouchMotion {
        time: u64,
        touch_id: u32,
        x_fixed: i32,
        y_fixed: i32,
    },
    TouchFrame,
    TouchCancel,
    TextInputPreedit {
        text: TextInputText,
        cursor_begin: u32,
        cursor_end: u32,
    },
    TextInputCommitString {
        text: TextInputText,
    },
}

impl ReservedEvent {
    /// Source reserved interface for this event.
    pub const fn interface(&self) -> InterfaceId {
        match self {
            Self::EmbeddedViewSlotRevoked { .. } => InterfaceId::EmbeddedView,
            Self::PointerEnter { .. }
            | Self::PointerLeave { .. }
            | Self::PointerMotion { .. }
            | Self::PointerButton { .. }
            | Self::PointerAxis { .. } => InterfaceId::Pointer,
            Self::TouchDown { .. }
            | Self::TouchUp { .. }
            | Self::TouchMotion { .. }
            | Self::TouchFrame
            | Self::TouchCancel => InterfaceId::Touch,
            Self::TextInputPreedit { .. } | Self::TextInputCommitString { .. } => {
                InterfaceId::TextInput
            }
        }
    }

    /// Opcode within [`Self::interface`].
    pub const fn opcode(&self) -> u16 {
        match self {
            Self::EmbeddedViewSlotRevoked { .. } => embedded_view_evt::SLOT_REVOKED,
            Self::PointerEnter { .. } => pointer_evt::ENTER,
            Self::PointerLeave { .. } => pointer_evt::LEAVE,
            Self::PointerMotion { .. } => pointer_evt::MOTION,
            Self::PointerButton { .. } => pointer_evt::BUTTON,
            Self::PointerAxis { .. } => pointer_evt::AXIS,
            Self::TouchDown { .. } => touch_evt::DOWN,
            Self::TouchUp { .. } => touch_evt::UP,
            Self::TouchMotion { .. } => touch_evt::MOTION,
            Self::TouchFrame => touch_evt::FRAME,
            Self::TouchCancel => touch_evt::CANCEL,
            Self::TextInputPreedit { .. } => text_input_evt::PREEDIT,
            Self::TextInputCommitString { .. } => text_input_evt::COMMIT_STRING,
        }
    }

    /// Delivery path (`Event` or `EventReserved`).
    pub const fn path(&self) -> DeliveryPath {
        match self {
            Self::EmbeddedViewSlotRevoked { .. } => DeliveryPath::EventReserved,
            _ => DeliveryPath::Event,
        }
    }
}

fn read_nonzero_u64(reader: &mut WireReader<'_>) -> Result<u64, ViolationReason> {
    let val = reader.read_u64()?;
    if val == 0 {
        Err(ViolationReason::OutOfRange)
    } else {
        Ok(val)
    }
}

fn read_text(reader: &mut WireReader<'_>) -> Result<TextInputText, ViolationReason> {
    TextInputText::from_str_checked(reader.read_str(MAX_TEXT_INPUT_BYTES)?)
}

fn write_nonzero_u64(writer: &mut WireWriter<'_>, val: u64) -> Result<(), EncodeError> {
    if val == 0 {
        return Err(EncodeError::InvalidField(ViolationReason::OutOfRange));
    }
    writer.write_u64(val)
}

pub(crate) fn encode_reserved_request_body(
    request: &ReservedRequest,
    writer: &mut WireWriter<'_>,
) -> Result<(), EncodeError> {
    match *request {
        ReservedRequest::EmbeddedViewAttachSlot {
            queued_before,
            slot_token,
            surface,
        } => {
            writer.write_u64(queued_before)?;
            write_nonzero_u64(writer, slot_token)?;
            writer.write_u32(surface.get())?;
        }
        ReservedRequest::EmbeddedViewSetBounds {
            x,
            y,
            width,
            height,
        } => {
            writer.write_u32(x)?;
            writer.write_u32(y)?;
            writer.write_u32(width)?;
            writer.write_u32(height)?;
        }
        ReservedRequest::EmbeddedViewDestroy
        | ReservedRequest::PointerDestroy
        | ReservedRequest::TouchDestroy
        | ReservedRequest::TextInputDisable
        | ReservedRequest::TextInputDestroy
        | ReservedRequest::ImeSessionDeactivate
        | ReservedRequest::ImeSessionDestroy => {}
        ReservedRequest::TextInputEnable { surface } => writer.write_u32(surface.get())?,
        ReservedRequest::TextInputSetSurroundingText {
            ref text,
            cursor,
            anchor,
        } => {
            writer.write_str(text.as_str(), MAX_TEXT_INPUT_BYTES)?;
            writer.write_u32(cursor)?;
            writer.write_u32(anchor)?;
        }
        ReservedRequest::TextInputCommitState { serial } => writer.write_u32(serial)?,
        ReservedRequest::ImeSessionActivate {
            queued_before,
            surface,
        } => {
            writer.write_u64(queued_before)?;
            writer.write_u32(surface.get())?;
        }
        ReservedRequest::ImeSessionCommit { ref text } => {
            writer.write_str(text.as_str(), MAX_TEXT_INPUT_BYTES)?;
        }
        ReservedRequest::ImeSessionPreedit {
            ref text,
            cursor_begin,
            cursor_end,
        } => {
            writer.write_str(text.as_str(), MAX_TEXT_INPUT_BYTES)?;
            writer.write_u32(cursor_begin)?;
            writer.write_u32(cursor_end)?;
        }
    }
    Ok(())
}

pub(crate) fn encode_reserved_event_body(
    event: &ReservedEvent,
    writer: &mut WireWriter<'_>,
) -> Result<(), EncodeError> {
    match *event {
        ReservedEvent::EmbeddedViewSlotRevoked { slot_token } => {
            write_nonzero_u64(writer, slot_token)?;
        }
        ReservedEvent::PointerEnter {
            surface,
            epoch,
            serial,
            x_fixed,
            y_fixed,
        } => {
            writer.write_u32(surface.get())?;
            write_nonzero_u64(writer, epoch.get())?;
            writer.write_u64(serial)?;
            writer.write_i32(x_fixed)?;
            writer.write_i32(y_fixed)?;
        }
        ReservedEvent::PointerLeave {
            surface,
            epoch,
            serial,
        } => {
            writer.write_u32(surface.get())?;
            write_nonzero_u64(writer, epoch.get())?;
            writer.write_u64(serial)?;
        }
        ReservedEvent::PointerMotion {
            time,
            x_fixed,
            y_fixed,
        } => {
            writer.write_u64(time)?;
            writer.write_i32(x_fixed)?;
            writer.write_i32(y_fixed)?;
        }
        ReservedEvent::PointerButton {
            time,
            button,
            pressed,
        } => {
            writer.write_u64(time)?;
            writer.write_u32(button)?;
            writer.write_bool(pressed)?;
        }
        ReservedEvent::PointerAxis {
            time,
            axis,
            value_fixed,
        } => {
            writer.write_u64(time)?;
            writer.write_u8(axis.to_wire())?;
            writer.write_i32(value_fixed)?;
        }
        ReservedEvent::TouchDown {
            surface,
            epoch,
            time,
            touch_id,
            x_fixed,
            y_fixed,
        } => {
            writer.write_u32(surface.get())?;
            write_nonzero_u64(writer, epoch.get())?;
            writer.write_u64(time)?;
            writer.write_u32(touch_id)?;
            writer.write_i32(x_fixed)?;
            writer.write_i32(y_fixed)?;
        }
        ReservedEvent::TouchUp { time, touch_id } => {
            writer.write_u64(time)?;
            writer.write_u32(touch_id)?;
        }
        ReservedEvent::TouchMotion {
            time,
            touch_id,
            x_fixed,
            y_fixed,
        } => {
            writer.write_u64(time)?;
            writer.write_u32(touch_id)?;
            writer.write_i32(x_fixed)?;
            writer.write_i32(y_fixed)?;
        }
        ReservedEvent::TouchFrame | ReservedEvent::TouchCancel => {}
        ReservedEvent::TextInputPreedit {
            ref text,
            cursor_begin,
            cursor_end,
        } => {
            writer.write_str(text.as_str(), MAX_TEXT_INPUT_BYTES)?;
            writer.write_u32(cursor_begin)?;
            writer.write_u32(cursor_end)?;
        }
        ReservedEvent::TextInputCommitString { ref text } => {
            writer.write_str(text.as_str(), MAX_TEXT_INPUT_BYTES)?;
        }
    }
    Ok(())
}

pub(crate) fn decode_reserved_request_body(
    interface: InterfaceId,
    opcode: u16,
    reader: &mut WireReader<'_>,
) -> Result<ReservedRequest, ViolationReason> {
    match (interface, opcode) {
        (InterfaceId::EmbeddedView, embedded_view_req::ATTACH_SLOT) => {
            Ok(ReservedRequest::EmbeddedViewAttachSlot {
                queued_before: reader.read_u64()?,
                slot_token: read_nonzero_u64(reader)?,
                surface: ObjectId::new(reader.read_u32()?)?,
            })
        }
        (InterfaceId::EmbeddedView, embedded_view_req::SET_BOUNDS) => {
            Ok(ReservedRequest::EmbeddedViewSetBounds {
                x: reader.read_u32()?,
                y: reader.read_u32()?,
                width: reader.read_u32()?,
                height: reader.read_u32()?,
            })
        }
        (InterfaceId::EmbeddedView, embedded_view_req::DESTROY) => {
            Ok(ReservedRequest::EmbeddedViewDestroy)
        }
        (InterfaceId::Pointer, pointer_req::DESTROY) => Ok(ReservedRequest::PointerDestroy),
        (InterfaceId::Touch, touch_req::DESTROY) => Ok(ReservedRequest::TouchDestroy),
        (InterfaceId::TextInput, text_input_req::ENABLE) => Ok(ReservedRequest::TextInputEnable {
            surface: ObjectId::new(reader.read_u32()?)?,
        }),
        (InterfaceId::TextInput, text_input_req::DISABLE) => Ok(ReservedRequest::TextInputDisable),
        (InterfaceId::TextInput, text_input_req::SET_SURROUNDING_TEXT) => {
            Ok(ReservedRequest::TextInputSetSurroundingText {
                text: read_text(reader)?,
                cursor: reader.read_u32()?,
                anchor: reader.read_u32()?,
            })
        }
        (InterfaceId::TextInput, text_input_req::COMMIT_STATE) => {
            Ok(ReservedRequest::TextInputCommitState {
                serial: reader.read_u32()?,
            })
        }
        (InterfaceId::TextInput, text_input_req::DESTROY) => Ok(ReservedRequest::TextInputDestroy),
        (InterfaceId::ImeSession, ime_session_req::ACTIVATE) => {
            Ok(ReservedRequest::ImeSessionActivate {
                queued_before: reader.read_u64()?,
                surface: ObjectId::new(reader.read_u32()?)?,
            })
        }
        (InterfaceId::ImeSession, ime_session_req::COMMIT) => {
            Ok(ReservedRequest::ImeSessionCommit {
                text: read_text(reader)?,
            })
        }
        (InterfaceId::ImeSession, ime_session_req::PREEDIT) => {
            Ok(ReservedRequest::ImeSessionPreedit {
                text: read_text(reader)?,
                cursor_begin: reader.read_u32()?,
                cursor_end: reader.read_u32()?,
            })
        }
        (InterfaceId::ImeSession, ime_session_req::DEACTIVATE) => {
            Ok(ReservedRequest::ImeSessionDeactivate)
        }
        (InterfaceId::ImeSession, ime_session_req::DESTROY) => {
            Ok(ReservedRequest::ImeSessionDestroy)
        }
        _ => Err(ViolationReason::UnknownOperation),
    }
}

pub(crate) fn decode_reserved_event_body(
    interface: InterfaceId,
    opcode: u16,
    reader: &mut WireReader<'_>,
) -> Result<ReservedEvent, ViolationReason> {
    match (interface, opcode) {
        (InterfaceId::EmbeddedView, embedded_view_evt::SLOT_REVOKED) => {
            Ok(ReservedEvent::EmbeddedViewSlotRevoked {
                slot_token: read_nonzero_u64(reader)?,
            })
        }
        (InterfaceId::Pointer, pointer_evt::ENTER) => Ok(ReservedEvent::PointerEnter {
            surface: ObjectId::new(reader.read_u32()?)?,
            epoch: Epoch::new(read_nonzero_u64(reader)?),
            serial: reader.read_u64()?,
            x_fixed: reader.read_i32()?,
            y_fixed: reader.read_i32()?,
        }),
        (InterfaceId::Pointer, pointer_evt::LEAVE) => Ok(ReservedEvent::PointerLeave {
            surface: ObjectId::new(reader.read_u32()?)?,
            epoch: Epoch::new(read_nonzero_u64(reader)?),
            serial: reader.read_u64()?,
        }),
        (InterfaceId::Pointer, pointer_evt::MOTION) => Ok(ReservedEvent::PointerMotion {
            time: reader.read_u64()?,
            x_fixed: reader.read_i32()?,
            y_fixed: reader.read_i32()?,
        }),
        (InterfaceId::Pointer, pointer_evt::BUTTON) => Ok(ReservedEvent::PointerButton {
            time: reader.read_u64()?,
            button: reader.read_u32()?,
            pressed: reader.read_bool()?,
        }),
        (InterfaceId::Pointer, pointer_evt::AXIS) => Ok(ReservedEvent::PointerAxis {
            time: reader.read_u64()?,
            axis: PointerAxis::from_wire(reader.read_u8()?)?,
            value_fixed: reader.read_i32()?,
        }),
        (InterfaceId::Touch, touch_evt::DOWN) => Ok(ReservedEvent::TouchDown {
            surface: ObjectId::new(reader.read_u32()?)?,
            epoch: Epoch::new(read_nonzero_u64(reader)?),
            time: reader.read_u64()?,
            touch_id: reader.read_u32()?,
            x_fixed: reader.read_i32()?,
            y_fixed: reader.read_i32()?,
        }),
        (InterfaceId::Touch, touch_evt::UP) => Ok(ReservedEvent::TouchUp {
            time: reader.read_u64()?,
            touch_id: reader.read_u32()?,
        }),
        (InterfaceId::Touch, touch_evt::MOTION) => Ok(ReservedEvent::TouchMotion {
            time: reader.read_u64()?,
            touch_id: reader.read_u32()?,
            x_fixed: reader.read_i32()?,
            y_fixed: reader.read_i32()?,
        }),
        (InterfaceId::Touch, touch_evt::FRAME) => Ok(ReservedEvent::TouchFrame),
        (InterfaceId::Touch, touch_evt::CANCEL) => Ok(ReservedEvent::TouchCancel),
        (InterfaceId::TextInput, text_input_evt::PREEDIT) => Ok(ReservedEvent::TextInputPreedit {
            text: read_text(reader)?,
            cursor_begin: reader.read_u32()?,
            cursor_end: reader.read_u32()?,
        }),
        (InterfaceId::TextInput, text_input_evt::COMMIT_STRING) => {
            Ok(ReservedEvent::TextInputCommitString {
                text: read_text(reader)?,
            })
        }
        _ => Err(ViolationReason::UnknownOperation),
    }
}
