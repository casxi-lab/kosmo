//! Zero-allocation canonical encoder and bounded decoder for all active core
//! v0 messages, privileged shell-extension messages, and reserved slot skeletons.

use kosmo_types::{BufferDesc, Epoch, FocusGen, KeyMeaning};

use crate::bounds::{
    HEADER_LEN, MAX_CLIPBOARD_BYTES, MAX_CLIPBOARD_TYPE_LEN, MAX_CLIPBOARD_TYPES, MAX_DAMAGE,
    MAX_INTERFACES, encode_session_version, frame_limit,
};
use crate::error::{EncodeError, ReplyStatus, ViolationReason};
use crate::messages::{
    DecodedEvent, DecodedRequest, Event, Message, Request, app_view_evt, app_view_req, buffer_evt,
    buffer_req, build_key_event, clipboard_evt, clipboard_req, frame_credit_evt, frame_credit_req,
    keyboard_evt, keyboard_req, output_evt, output_req, popup_evt, popup_req,
    presentation_feedback_evt, presentation_feedback_req, seat_evt, seat_req, session_evt,
    session_req, surface_req, validate_key_event,
};
use crate::reserved::{
    decode_reserved_event_body, decode_reserved_request_body, encode_reserved_event_body,
    encode_reserved_request_body,
};
use crate::session::ObjectTable;
use crate::shell_ext::{
    decode_shell_event_body, decode_shell_request_body, encode_shell_event_body,
    encode_shell_request_body,
};
use crate::types::{
    ClipboardPayload, ClipboardTypeList, ClipboardTypeTag, DamageRectList, Direction, FormatSet,
    InterfaceId, InterfaceList, InterfaceOffer, ObjectId, OutputTransform, RawDamageRect,
    SeatCapabilities, key_action_to_wire, pixel_format_from_wire, pixel_format_to_wire,
};
use crate::wire::{FrameHeader, WireReader, WireWriter};

fn write_create_header(
    writer: &mut WireWriter<'_>,
    queued_before: u64,
    new_id: ObjectId,
    version: u32,
) -> Result<(), EncodeError> {
    if version == 0 {
        return Err(EncodeError::InvalidField(ViolationReason::OutOfRange));
    }
    writer.write_u64(queued_before)?;
    writer.write_u32(new_id.get())?;
    writer.write_u32(version)
}

fn read_create_header(
    reader: &mut WireReader<'_>,
) -> Result<(u64, ObjectId, u32), ViolationReason> {
    let queued_before = reader.read_u64()?;
    let new_id = ObjectId::new(reader.read_u32()?)?;
    let version = reader.read_u32()?;
    if version == 0 {
        return Err(ViolationReason::OutOfRange);
    }
    Ok((queued_before, new_id, version))
}

fn write_clipboard_tag(
    writer: &mut WireWriter<'_>,
    tag: &ClipboardTypeTag,
) -> Result<(), EncodeError> {
    if tag.is_empty() {
        return Err(EncodeError::InvalidField(ViolationReason::OutOfRange));
    }
    writer.write_str(tag.as_str(), MAX_CLIPBOARD_TYPE_LEN)
}

fn read_clipboard_tag(reader: &mut WireReader<'_>) -> Result<ClipboardTypeTag, ViolationReason> {
    let raw = reader.read_str(MAX_CLIPBOARD_TYPE_LEN)?;
    if raw.is_empty() {
        return Err(ViolationReason::OutOfRange);
    }
    ClipboardTypeTag::from_str_checked(raw)
}

fn write_damage(writer: &mut WireWriter<'_>, damage: &DamageRectList) -> Result<(), EncodeError> {
    writer.write_array_with(damage.as_slice(), MAX_DAMAGE, |w, rect| {
        w.write_u32(rect.x)?;
        w.write_u32(rect.y)?;
        w.write_u32(rect.width)?;
        w.write_u32(rect.height)
    })
}

/// Encodes a client-to-server [`Request`] into `dst`, returning the total frame byte length.
pub fn encode_request(
    object: ObjectId,
    request: &Request,
    dst: &mut [u8],
) -> Result<usize, EncodeError> {
    let mut writer = WireWriter::new_frame_with_limit(
        dst,
        frame_limit(encode_session_version(request.interface())),
    )?;
    match *request {
        Request::Hello {
            queued_before,
            major,
            session_version,
        } => {
            if session_version == 0 {
                return Err(EncodeError::InvalidField(ViolationReason::OutOfRange));
            }
            writer.write_u64(queued_before)?;
            writer.write_u16(major)?;
            writer.write_u32(session_version)?;
        }
        Request::Bind {
            queued_before,
            interface,
            version,
            new_id,
        } => {
            if interface == 0 || version == 0 {
                return Err(EncodeError::InvalidField(ViolationReason::OutOfRange));
            }
            writer.write_u64(queued_before)?;
            writer.write_u16(interface)?;
            writer.write_u32(version)?;
            writer.write_u32(new_id.get())?;
        }
        Request::CreateBuffer {
            queued_before,
            new_id,
            version,
            width,
            height,
            stride,
            format,
        } => {
            let format_code = pixel_format_to_wire(format);
            if format_code == 0 {
                return Err(EncodeError::InvalidField(ViolationReason::OutOfRange));
            }
            write_create_header(&mut writer, queued_before, new_id, version)?;
            writer.write_u32(width)?;
            writer.write_u32(height)?;
            writer.write_u32(stride)?;
            writer.write_u16(format_code)?;
        }
        Request::CreateSurface {
            queued_before,
            new_id,
            version,
        }
        | Request::SurfaceRequestFrame {
            queued_before,
            new_id,
            version,
        }
        | Request::SeatGetKeyboard {
            queued_before,
            new_id,
            version,
        } => write_create_header(&mut writer, queued_before, new_id, version)?,
        Request::CreateAppView {
            queued_before,
            new_id,
            version,
            surface,
        } => {
            write_create_header(&mut writer, queued_before, new_id, version)?;
            writer.write_u32(surface.get())?;
        }
        Request::Pong { serial } | Request::AppViewAckConfigure { serial } => {
            writer.write_u32(serial)?;
        }
        Request::CreatePopup {
            queued_before,
            new_id,
            version,
            surface,
            parent,
            anchor_x,
            anchor_y,
            anchor_width,
            anchor_height,
            width,
            height,
        } => {
            write_create_header(&mut writer, queued_before, new_id, version)?;
            writer.write_u32(surface.get())?;
            writer.write_u32(parent.get())?;
            writer.write_u32(anchor_x)?;
            writer.write_u32(anchor_y)?;
            writer.write_u32(anchor_width)?;
            writer.write_u32(anchor_height)?;
            writer.write_u32(width)?;
            writer.write_u32(height)?;
        }
        Request::CreateDialog {
            queued_before,
            new_id,
            version,
            surface,
            parent,
            modal,
        } => {
            write_create_header(&mut writer, queued_before, new_id, version)?;
            writer.write_u32(surface.get())?;
            writer.write_u32(parent)?;
            writer.write_bool(modal)?;
        }
        Request::BufferDestroy
        | Request::SurfaceDestroy
        | Request::AppViewDestroy
        | Request::SeatDestroy
        | Request::KeyboardDestroy
        | Request::PopupDestroy
        | Request::ClipboardDestroy
        | Request::OutputDestroy
        | Request::FrameCreditDestroy
        | Request::PresentationFeedbackDestroy => {}
        Request::SurfaceCommit {
            seq,
            buffer,
            ref damage,
        } => {
            writer.write_u64(seq)?;
            writer.write_u32(buffer.get())?;
            write_damage(&mut writer, damage)?;
        }
        Request::SurfaceCommitV2 {
            seq,
            buffer,
            ref damage,
            trace,
        } => {
            writer.write_u64(seq)?;
            writer.write_u32(buffer.get())?;
            write_damage(&mut writer, damage)?;
            writer.write_u64(trace)?;
        }
        Request::SurfaceRequestFeedback {
            queued_before,
            new_id,
            version,
            commit_seq,
        } => {
            write_create_header(&mut writer, queued_before, new_id, version)?;
            writer.write_u64(commit_seq)?;
        }
        Request::PopupReposition {
            queued_before,
            anchor_x,
            anchor_y,
            anchor_width,
            anchor_height,
            width,
            height,
        } => {
            writer.write_u64(queued_before)?;
            writer.write_u32(anchor_x)?;
            writer.write_u32(anchor_y)?;
            writer.write_u32(anchor_width)?;
            writer.write_u32(anchor_height)?;
            writer.write_u32(width)?;
            writer.write_u32(height)?;
        }
        Request::ClipboardSetSnapshot {
            queued_before,
            focus_surface,
            input_serial,
            ref types,
            ref payload,
        } => {
            if types.is_empty() {
                return Err(EncodeError::InvalidField(ViolationReason::OutOfRange));
            }
            if types.len() > MAX_CLIPBOARD_TYPES {
                return Err(EncodeError::TooLong);
            }
            writer.write_u64(queued_before)?;
            writer.write_u32(focus_surface.get())?;
            writer.write_u64(input_serial)?;
            let count = u32::try_from(types.len()).map_err(|_| EncodeError::TooLong)?;
            writer.write_u32(count)?;
            for tag in types.as_slice() {
                write_clipboard_tag(&mut writer, tag)?;
            }
            writer.write_bytes(payload.as_slice(), MAX_CLIPBOARD_BYTES)?;
        }
        Request::ClipboardReadSnapshot {
            queued_before,
            focus_surface,
            input_serial,
            expected_version,
            ref wanted_type,
        } => {
            writer.write_u64(queued_before)?;
            writer.write_u32(focus_surface.get())?;
            writer.write_u64(input_serial)?;
            writer.write_u64(expected_version)?;
            write_clipboard_tag(&mut writer, wanted_type)?;
        }
        Request::ClipboardClear { queued_before } => {
            writer.write_u64(queued_before)?;
        }
        Request::Shell(ref shell_req) => {
            encode_shell_request_body(shell_req, &mut writer)?;
        }
        Request::Reserved(ref res_req) => {
            encode_reserved_request_body(res_req, &mut writer)?;
        }
    }
    writer.finish_frame(object.get(), request.opcode())
}

/// Encodes a server-to-client [`Event`] into `dst`, returning the total frame byte length.
pub fn encode_event(object: ObjectId, event: &Event, dst: &mut [u8]) -> Result<usize, EncodeError> {
    let mut writer = WireWriter::new_frame_with_limit(
        dst,
        frame_limit(encode_session_version(event.interface())),
    )?;
    match *event {
        Event::Welcome {
            epoch,
            formats,
            output_width,
            output_height,
            session_version,
            interfaces,
        } => {
            if session_version == 0 || FormatSet::from_bits_checked(formats.bits()).is_err() {
                return Err(EncodeError::InvalidField(ViolationReason::OutOfRange));
            }
            for offer in interfaces.as_slice() {
                if offer.version == 0 || offer.interface.is_reserved() {
                    return Err(EncodeError::InvalidField(ViolationReason::OutOfRange));
                }
            }
            writer.write_u64(epoch.get())?;
            writer.write_u32(formats.bits())?;
            writer.write_u32(output_width)?;
            writer.write_u32(output_height)?;
            writer.write_u32(session_version)?;
            writer.write_array_with(interfaces.as_slice(), MAX_INTERFACES, |w, offer| {
                w.write_u16(offer.interface.number())?;
                w.write_u32(offer.version)
            })?;
        }
        Event::Reply { status, detail } => {
            writer.write_u16(status.code())?;
            writer.write_u32(detail)?;
        }
        Event::Ping { serial } => {
            writer.write_u32(serial)?;
        }
        Event::Violation {
            reason,
            opcode,
            object: offending_object,
        } => {
            writer.write_u16(reason.code())?;
            writer.write_u16(opcode)?;
            writer.write_u32(offending_object)?;
        }
        Event::SessionLost { epoch } => {
            if epoch.get() == 0 {
                return Err(EncodeError::InvalidField(ViolationReason::OutOfRange));
            }
            writer.write_u64(epoch.get())?;
        }
        Event::BufferReleased { commit_seq } => {
            writer.write_u64(commit_seq)?;
        }
        Event::AppViewConfigure { width, height } => {
            writer.write_u32(width)?;
            writer.write_u32(height)?;
        }
        Event::AppViewConfigureV2 {
            width,
            height,
            serial,
        } => {
            writer.write_u32(width)?;
            writer.write_u32(height)?;
            writer.write_u32(serial)?;
        }
        Event::SeatCapabilities { caps } => {
            if SeatCapabilities::from_bits_checked(caps.bits()).is_err() {
                return Err(EncodeError::InvalidField(ViolationReason::OutOfRange));
            }
            writer.write_u32(caps.bits())?;
        }
        Event::KeyboardEnter {
            surface,
            epoch,
            focus_gen,
        }
        | Event::KeyboardLeave {
            surface,
            epoch,
            focus_gen,
        } => {
            writer.write_u32(surface.get())?;
            writer.write_u64(epoch.get())?;
            writer.write_u64(focus_gen.get())?;
        }
        Event::KeyboardKey {
            surface,
            epoch,
            focus_gen,
            event: key,
        } => {
            encode_keyboard_key_fields(surface, epoch, focus_gen, &key, 1, &mut writer)?;
        }
        Event::KeyboardKeyV2 {
            surface,
            epoch,
            focus_gen,
            event: key,
            trace,
        } => {
            encode_keyboard_key_fields(surface, epoch, focus_gen, &key, 2, &mut writer)?;
            writer.write_u64(trace)?;
        }
        Event::KeyboardOverflow | Event::PopupDismissed => {}
        Event::PopupConfigure {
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
        Event::ClipboardOfferAvailable { version, ref types } => {
            if types.len() > MAX_CLIPBOARD_TYPES {
                return Err(EncodeError::TooLong);
            }
            writer.write_u64(version)?;
            let count = u32::try_from(types.len()).map_err(|_| EncodeError::TooLong)?;
            writer.write_u32(count)?;
            for tag in types.as_slice() {
                write_clipboard_tag(&mut writer, tag)?;
            }
        }
        Event::ClipboardSnapshotData {
            version,
            ref type_tag,
            ref payload,
        } => {
            writer.write_u64(version)?;
            write_clipboard_tag(&mut writer, type_tag)?;
            writer.write_bytes(payload.as_slice(), MAX_CLIPBOARD_BYTES)?;
        }
        Event::OutputGeometry {
            output_id,
            x,
            y,
            logical_width,
            logical_height,
            transform,
            scale_num,
            scale_den,
        } => {
            if scale_num == 0 || scale_den == 0 {
                return Err(EncodeError::InvalidField(ViolationReason::OutOfRange));
            }
            writer.write_u32(output_id)?;
            writer.write_u32(x)?;
            writer.write_u32(y)?;
            writer.write_u32(logical_width)?;
            writer.write_u32(logical_height)?;
            writer.write_u8(transform.to_wire())?;
            writer.write_u32(scale_num)?;
            writer.write_u32(scale_den)?;
        }
        Event::OutputModeChanged {
            output_id,
            logical_width,
            logical_height,
            refresh_millihz,
        } => {
            writer.write_u32(output_id)?;
            writer.write_u32(logical_width)?;
            writer.write_u32(logical_height)?;
            writer.write_u32(refresh_millihz)?;
        }
        Event::OutputRemoved { output_id } | Event::OutputDone { output_id } => {
            writer.write_u32(output_id)?;
        }
        Event::FrameCredit {
            target_time,
            interval_ns,
        } => {
            writer.write_u64(target_time)?;
            writer.write_u64(interval_ns)?;
        }
        Event::PresentationPresented {
            commit_seq,
            time,
            trace,
        } => {
            writer.write_u64(commit_seq)?;
            writer.write_u64(time)?;
            writer.write_u64(trace)?;
        }
        Event::PresentationDiscarded { commit_seq, trace } => {
            writer.write_u64(commit_seq)?;
            writer.write_u64(trace)?;
        }
        Event::Shell(ref shell_evt) => {
            encode_shell_event_body(shell_evt, &mut writer)?;
        }
        Event::Reserved(ref res_evt) => {
            encode_reserved_event_body(res_evt, &mut writer)?;
        }
    }
    writer.finish_frame(object.get(), event.opcode())
}

fn encode_keyboard_key_fields(
    surface: ObjectId,
    epoch: Epoch,
    focus_gen: FocusGen,
    key: &kosmo_types::KeyEvent,
    version: u32,
    writer: &mut WireWriter<'_>,
) -> Result<(), EncodeError> {
    validate_key_event(key, version).map_err(EncodeError::InvalidField)?;
    let action_code = key_action_to_wire(key.action);
    if action_code == u8::MAX {
        return Err(EncodeError::InvalidField(ViolationReason::OutOfRange));
    }
    let (meaning_kind, meaning_value): (u16, u32) = match key.meaning {
        KeyMeaning::Char(ch) => (1, u32::from(ch)),
        KeyMeaning::Named(named) => (2, u32::from(named.number())),
    };
    writer.write_u32(surface.get())?;
    writer.write_u64(epoch.get())?;
    writer.write_u64(focus_gen.get())?;
    writer.write_u16(key.usage.page)?;
    writer.write_u16(key.usage.id)?;
    writer.write_u16(meaning_kind)?;
    writer.write_u32(meaning_value)?;
    writer.write_u16(key.mods.bits())?;
    writer.write_u8(action_code)?;
    writer.write_bool(key.synthetic)?;
    writer.write_u64(key.time.as_nanos())?;
    Ok(())
}

/// Encodes any [`Message`] into `dst`, returning the total frame byte length.
pub fn encode_message(
    object: ObjectId,
    message: &Message,
    dst: &mut [u8],
) -> Result<usize, EncodeError> {
    match message {
        Message::Request(req) => encode_request(object, req, dst),
        Message::Event(evt) => encode_event(object, evt, dst),
    }
}

/// Decodes a client-to-server request frame against the live `table` without heap allocation.
pub fn decode_request(
    bytes: &[u8],
    table: &ObjectTable,
) -> Result<DecodedRequest, ViolationReason> {
    let header = FrameHeader::parse_with_limit(bytes, table.max_frame_size())?;
    let object = ObjectId::new(header.object).map_err(|_| ViolationReason::UnknownObject)?;
    let (interface, version) = table.get(object).ok_or(ViolationReason::UnknownObject)?;
    let body = bytes
        .get(HEADER_LEN..header.length as usize)
        .ok_or(ViolationReason::Truncated)?;
    let request = decode_request_body(interface, version, header.opcode, body)?;
    Ok(DecodedRequest {
        object,
        version,
        request,
    })
}

/// Decodes a server-to-client event frame against the live `table` without heap allocation.
pub fn decode_event(bytes: &[u8], table: &ObjectTable) -> Result<DecodedEvent, ViolationReason> {
    let header = FrameHeader::parse_with_limit(bytes, table.max_frame_size())?;
    let object = ObjectId::new(header.object).map_err(|_| ViolationReason::UnknownObject)?;
    let (interface, version) = table.get(object).ok_or(ViolationReason::UnknownObject)?;
    let body = bytes
        .get(HEADER_LEN..header.length as usize)
        .ok_or(ViolationReason::Truncated)?;
    let event = decode_event_body(interface, version, header.opcode, body)?;
    Ok(DecodedEvent {
        object,
        version,
        event,
    })
}

/// Stateless frame decoder for a known `(interface, version, direction)` without an
/// [`ObjectTable`].
///
/// Because no session table is present, this helper derives its frame bound via
/// [`frame_limit`] from `(interface, version)` alone (`MAX_FRAME_V2` for `Clipboard` or
/// `Session` v2+, `MAX_FRAME` otherwise). Production server and client paths must use
/// [`decode_request`] or [`decode_event`] with a live [`ObjectTable`] so the negotiated
/// `Session` version governs the wire frame limit.
pub fn decode_with_interface(
    bytes: &[u8],
    interface: InterfaceId,
    version: u32,
    direction: Direction,
) -> Result<(ObjectId, Message), ViolationReason> {
    let session_ver = if interface == InterfaceId::Session {
        version
    } else {
        encode_session_version(interface)
    };
    decode_with_interface_and_limit(
        bytes,
        interface,
        version,
        direction,
        frame_limit(session_ver),
    )
}

/// Decodes a frame for a known `(interface, version, direction)` under an explicit `max_frame` cap.
pub fn decode_with_interface_and_limit(
    bytes: &[u8],
    interface: InterfaceId,
    version: u32,
    direction: Direction,
    max_frame: usize,
) -> Result<(ObjectId, Message), ViolationReason> {
    if version == 0 {
        return Err(ViolationReason::OutOfRange);
    }
    let header = FrameHeader::parse_with_limit(bytes, max_frame)?;
    let object = ObjectId::new(header.object).map_err(|_| ViolationReason::UnknownObject)?;
    let body = bytes
        .get(HEADER_LEN..header.length as usize)
        .ok_or(ViolationReason::Truncated)?;
    let message = match direction {
        Direction::Request => Message::Request(decode_request_body(
            interface,
            version,
            header.opcode,
            body,
        )?),
        Direction::Event => {
            Message::Event(decode_event_body(interface, version, header.opcode, body)?)
        }
    };
    Ok((object, message))
}

fn decode_clipboard_types(
    reader: &mut WireReader<'_>,
    allow_empty: bool,
) -> Result<ClipboardTypeList, ViolationReason> {
    let count = reader.read_u32()? as usize;
    if count > MAX_CLIPBOARD_TYPES {
        return Err(ViolationReason::TooLong);
    }
    if !allow_empty && count == 0 {
        return Err(ViolationReason::OutOfRange);
    }
    let mut types = ClipboardTypeList::new();
    for _ in 0..count {
        types.push(read_clipboard_tag(reader)?)?;
    }
    Ok(types)
}

fn decode_request_body(
    interface: InterfaceId,
    version: u32,
    opcode: u16,
    body: &[u8],
) -> Result<Request, ViolationReason> {
    if version == 0 {
        return Err(ViolationReason::OutOfRange);
    }
    let mut reader = WireReader::new(body);
    let req = match (interface, opcode) {
        (InterfaceId::Session, session_req::HELLO) => {
            let queued_before = reader.read_u64()?;
            let major = reader.read_u16()?;
            let session_version = reader.read_u32()?;
            if session_version == 0 {
                return Err(ViolationReason::OutOfRange);
            }
            Request::Hello {
                queued_before,
                major,
                session_version,
            }
        }
        (InterfaceId::Session, session_req::BIND) => {
            let queued_before = reader.read_u64()?;
            let iface = reader.read_u16()?;
            if iface == 0 {
                return Err(ViolationReason::OutOfRange);
            }
            let obj_version = reader.read_u32()?;
            if obj_version == 0 {
                return Err(ViolationReason::OutOfRange);
            }
            let new_id = ObjectId::new(reader.read_u32()?)?;
            Request::Bind {
                queued_before,
                interface: iface,
                version: obj_version,
                new_id,
            }
        }
        (InterfaceId::Session, session_req::CREATE_BUFFER) => {
            let (queued_before, new_id, obj_version) = read_create_header(&mut reader)?;
            Request::CreateBuffer {
                queued_before,
                new_id,
                version: obj_version,
                width: reader.read_u32()?,
                height: reader.read_u32()?,
                stride: reader.read_u32()?,
                format: pixel_format_from_wire(reader.read_u16()?)?,
            }
        }
        (InterfaceId::Session, session_req::CREATE_SURFACE) => {
            let (queued_before, new_id, obj_version) = read_create_header(&mut reader)?;
            Request::CreateSurface {
                queued_before,
                new_id,
                version: obj_version,
            }
        }
        (InterfaceId::Session, session_req::CREATE_APP_VIEW) => {
            let (queued_before, new_id, obj_version) = read_create_header(&mut reader)?;
            Request::CreateAppView {
                queued_before,
                new_id,
                version: obj_version,
                surface: ObjectId::new(reader.read_u32()?)?,
            }
        }
        (InterfaceId::Session, session_req::PONG) => Request::Pong {
            serial: reader.read_u32()?,
        },
        (InterfaceId::Session, session_req::CREATE_POPUP) if version >= 2 => {
            let (queued_before, new_id, obj_version) = read_create_header(&mut reader)?;
            Request::CreatePopup {
                queued_before,
                new_id,
                version: obj_version,
                surface: ObjectId::new(reader.read_u32()?)?,
                parent: ObjectId::new(reader.read_u32()?)?,
                anchor_x: reader.read_u32()?,
                anchor_y: reader.read_u32()?,
                anchor_width: reader.read_u32()?,
                anchor_height: reader.read_u32()?,
                width: reader.read_u32()?,
                height: reader.read_u32()?,
            }
        }
        (InterfaceId::Session, session_req::CREATE_DIALOG) if version >= 2 => {
            let (queued_before, new_id, obj_version) = read_create_header(&mut reader)?;
            Request::CreateDialog {
                queued_before,
                new_id,
                version: obj_version,
                surface: ObjectId::new(reader.read_u32()?)?,
                parent: reader.read_u32()?,
                modal: reader.read_bool()?,
            }
        }
        (InterfaceId::Buffer, buffer_req::DESTROY) => Request::BufferDestroy,
        (InterfaceId::Surface, surface_req::COMMIT) => {
            let seq = reader.read_u64()?;
            let buffer = ObjectId::new(reader.read_u32()?)?;
            let mut damage = DamageRectList::new();
            reader.read_array_with(MAX_DAMAGE, 4, |sub| {
                let x = sub.read_u32()?;
                let y = sub.read_u32()?;
                let width = sub.read_u32()?;
                let height = sub.read_u32()?;
                damage.push(RawDamageRect::new(x, y, width, height))
            })?;
            if version >= 2 {
                Request::SurfaceCommitV2 {
                    seq,
                    buffer,
                    damage,
                    trace: reader.read_u64()?,
                }
            } else {
                Request::SurfaceCommit {
                    seq,
                    buffer,
                    damage,
                }
            }
        }
        (InterfaceId::Surface, surface_req::DESTROY) => Request::SurfaceDestroy,
        (InterfaceId::Surface, surface_req::REQUEST_FRAME) if version >= 2 => {
            let (queued_before, new_id, obj_version) = read_create_header(&mut reader)?;
            Request::SurfaceRequestFrame {
                queued_before,
                new_id,
                version: obj_version,
            }
        }
        (InterfaceId::Surface, surface_req::REQUEST_FEEDBACK) if version >= 2 => {
            let (queued_before, new_id, obj_version) = read_create_header(&mut reader)?;
            Request::SurfaceRequestFeedback {
                queued_before,
                new_id,
                version: obj_version,
                commit_seq: reader.read_u64()?,
            }
        }
        (InterfaceId::AppView, app_view_req::DESTROY) => Request::AppViewDestroy,
        (InterfaceId::AppView, app_view_req::ACK_CONFIGURE) if version >= 2 => {
            Request::AppViewAckConfigure {
                serial: reader.read_u32()?,
            }
        }
        (InterfaceId::Seat, seat_req::GET_KEYBOARD) => {
            let (queued_before, new_id, obj_version) = read_create_header(&mut reader)?;
            Request::SeatGetKeyboard {
                queued_before,
                new_id,
                version: obj_version,
            }
        }
        (InterfaceId::Seat, seat_req::DESTROY) => Request::SeatDestroy,
        (InterfaceId::Keyboard, keyboard_req::DESTROY) => Request::KeyboardDestroy,
        (InterfaceId::Popup, popup_req::REPOSITION) => {
            let queued_before = reader.read_u64()?;
            let anchor_x = reader.read_u32()?;
            let anchor_y = reader.read_u32()?;
            let anchor_width = reader.read_u32()?;
            let anchor_height = reader.read_u32()?;
            let width = reader.read_u32()?;
            let height = reader.read_u32()?;
            Request::PopupReposition {
                queued_before,
                anchor_x,
                anchor_y,
                anchor_width,
                anchor_height,
                width,
                height,
            }
        }
        (InterfaceId::Popup, popup_req::DESTROY) => Request::PopupDestroy,
        (InterfaceId::Clipboard, clipboard_req::SET_SNAPSHOT) => {
            let queued_before = reader.read_u64()?;
            let focus_surface = ObjectId::new(reader.read_u32()?)?;
            let input_serial = reader.read_u64()?;
            let types = decode_clipboard_types(&mut reader, false)?;
            let payload = ClipboardPayload::from_slice(reader.read_bytes(MAX_CLIPBOARD_BYTES)?)?;
            Request::ClipboardSetSnapshot {
                queued_before,
                focus_surface,
                input_serial,
                types,
                payload,
            }
        }
        (InterfaceId::Clipboard, clipboard_req::READ_SNAPSHOT) => Request::ClipboardReadSnapshot {
            queued_before: reader.read_u64()?,
            focus_surface: ObjectId::new(reader.read_u32()?)?,
            input_serial: reader.read_u64()?,
            expected_version: reader.read_u64()?,
            wanted_type: read_clipboard_tag(&mut reader)?,
        },
        (InterfaceId::Clipboard, clipboard_req::CLEAR) => {
            let queued_before = reader.read_u64()?;
            Request::ClipboardClear { queued_before }
        }
        (InterfaceId::Clipboard, clipboard_req::DESTROY) => Request::ClipboardDestroy,
        (InterfaceId::Output, output_req::DESTROY) => Request::OutputDestroy,
        (InterfaceId::FrameCredit, frame_credit_req::DESTROY) => Request::FrameCreditDestroy,
        (InterfaceId::PresentationFeedback, presentation_feedback_req::DESTROY) => {
            Request::PresentationFeedbackDestroy
        }
        (InterfaceId::ShellManager | InterfaceId::ShellSurface, op) => Request::Shell(
            decode_shell_request_body(interface, version, op, &mut reader)?,
        ),
        (
            InterfaceId::EmbeddedView
            | InterfaceId::Pointer
            | InterfaceId::Touch
            | InterfaceId::TextInput
            | InterfaceId::ImeSession,
            op,
        ) => Request::Reserved(decode_reserved_request_body(interface, op, &mut reader)?),
        _ => return Err(ViolationReason::UnknownOperation),
    };
    reader.finish()?;
    Ok(req)
}

fn decode_event_body(
    interface: InterfaceId,
    version: u32,
    opcode: u16,
    body: &[u8],
) -> Result<Event, ViolationReason> {
    if version == 0 {
        return Err(ViolationReason::OutOfRange);
    }
    let mut reader = WireReader::new(body);
    let evt = match (interface, opcode) {
        (InterfaceId::Session, session_evt::WELCOME) => {
            let epoch = Epoch::new(reader.read_u64()?);
            let formats = FormatSet::from_bits_checked(reader.read_u32()?)?;
            let output_width = reader.read_u32()?;
            let output_height = reader.read_u32()?;
            let session_version = reader.read_u32()?;
            if session_version == 0 {
                return Err(ViolationReason::OutOfRange);
            }
            let mut interfaces = InterfaceList::new();
            reader.read_array_with(MAX_INTERFACES, 2, |sub| {
                let iface = InterfaceId::from_active_raw(sub.read_u16()?)?;
                let ver = sub.read_u32()?;
                let offer = InterfaceOffer::new(iface, ver)?;
                interfaces.push(offer)
            })?;
            Event::Welcome {
                epoch,
                formats,
                output_width,
                output_height,
                session_version,
                interfaces,
            }
        }
        (InterfaceId::Session, session_evt::REPLY) => {
            let status = ReplyStatus::from_code(reader.read_u16()?)?;
            let detail = reader.read_u32()?;
            Event::Reply { status, detail }
        }
        (InterfaceId::Session, session_evt::PING) => {
            let serial = reader.read_u32()?;
            Event::Ping { serial }
        }
        (InterfaceId::Session, session_evt::VIOLATION) => {
            let reason = ViolationReason::from_code(reader.read_u16()?)
                .ok_or(ViolationReason::OutOfRange)?;
            let offending_opcode = reader.read_u16()?;
            let offending_object = reader.read_u32()?;
            Event::Violation {
                reason,
                opcode: offending_opcode,
                object: offending_object,
            }
        }
        (InterfaceId::Session, session_evt::LOST) if version >= 2 => {
            let epoch_raw = reader.read_u64()?;
            if epoch_raw == 0 {
                return Err(ViolationReason::OutOfRange);
            }
            Event::SessionLost {
                epoch: Epoch::new(epoch_raw),
            }
        }
        (InterfaceId::Buffer, buffer_evt::RELEASED) => {
            let commit_seq = reader.read_u64()?;
            Event::BufferReleased { commit_seq }
        }
        (InterfaceId::AppView, app_view_evt::CONFIGURE) => {
            let width = reader.read_u32()?;
            let height = reader.read_u32()?;
            if version >= 2 {
                let serial = reader.read_u32()?;
                Event::AppViewConfigureV2 {
                    width,
                    height,
                    serial,
                }
            } else {
                Event::AppViewConfigure { width, height }
            }
        }
        (InterfaceId::Seat, seat_evt::CAPABILITIES) if version >= 2 => {
            let caps = SeatCapabilities::from_bits_checked(reader.read_u32()?)?;
            Event::SeatCapabilities { caps }
        }
        (InterfaceId::Keyboard, keyboard_evt::ENTER) => {
            let surface = ObjectId::new(reader.read_u32()?)?;
            let epoch = Epoch::new(reader.read_u64()?);
            let focus_gen = FocusGen::new(reader.read_u64()?);
            Event::KeyboardEnter {
                surface,
                epoch,
                focus_gen,
            }
        }
        (InterfaceId::Keyboard, keyboard_evt::LEAVE) => {
            let surface = ObjectId::new(reader.read_u32()?)?;
            let epoch = Epoch::new(reader.read_u64()?);
            let focus_gen = FocusGen::new(reader.read_u64()?);
            Event::KeyboardLeave {
                surface,
                epoch,
                focus_gen,
            }
        }
        (InterfaceId::Keyboard, keyboard_evt::KEY) => {
            let surface = ObjectId::new(reader.read_u32()?)?;
            let epoch = Epoch::new(reader.read_u64()?);
            let focus_gen = FocusGen::new(reader.read_u64()?);
            let usage_page = reader.read_u16()?;
            let usage_id = reader.read_u16()?;
            let meaning_kind = reader.read_u16()?;
            let meaning_value = reader.read_u32()?;
            let mods = reader.read_u16()?;
            let action = reader.read_u8()?;
            let synthetic = reader.read_bool()?;
            let time_nanos = reader.read_u64()?;
            let event = build_key_event(
                usage_page,
                usage_id,
                meaning_kind,
                meaning_value,
                mods,
                action,
                synthetic,
                time_nanos,
                version,
            )?;
            if version >= 2 {
                let trace = reader.read_u64()?;
                Event::KeyboardKeyV2 {
                    surface,
                    epoch,
                    focus_gen,
                    event,
                    trace,
                }
            } else {
                Event::KeyboardKey {
                    surface,
                    epoch,
                    focus_gen,
                    event,
                }
            }
        }
        (InterfaceId::Keyboard, keyboard_evt::OVERFLOW) => Event::KeyboardOverflow,
        (InterfaceId::Popup, popup_evt::CONFIGURE) => {
            let x = reader.read_u32()?;
            let y = reader.read_u32()?;
            let width = reader.read_u32()?;
            let height = reader.read_u32()?;
            Event::PopupConfigure {
                x,
                y,
                width,
                height,
            }
        }
        (InterfaceId::Popup, popup_evt::DISMISSED) => Event::PopupDismissed,
        (InterfaceId::Clipboard, clipboard_evt::OFFER_AVAILABLE) => {
            let clip_version = reader.read_u64()?;
            let types = decode_clipboard_types(&mut reader, true)?;
            Event::ClipboardOfferAvailable {
                version: clip_version,
                types,
            }
        }
        (InterfaceId::Clipboard, clipboard_evt::SNAPSHOT_DATA) => Event::ClipboardSnapshotData {
            version: reader.read_u64()?,
            type_tag: read_clipboard_tag(&mut reader)?,
            payload: ClipboardPayload::from_slice(reader.read_bytes(MAX_CLIPBOARD_BYTES)?)?,
        },
        (InterfaceId::Output, output_evt::GEOMETRY) => {
            let output_id = reader.read_u32()?;
            let x = reader.read_u32()?;
            let y = reader.read_u32()?;
            let logical_width = reader.read_u32()?;
            let logical_height = reader.read_u32()?;
            let transform = OutputTransform::from_wire(reader.read_u8()?)?;
            let scale_num = reader.read_u32()?;
            let scale_den = reader.read_u32()?;
            if scale_num == 0 || scale_den == 0 {
                return Err(ViolationReason::OutOfRange);
            }
            Event::OutputGeometry {
                output_id,
                x,
                y,
                logical_width,
                logical_height,
                transform,
                scale_num,
                scale_den,
            }
        }
        (InterfaceId::Output, output_evt::MODE_CHANGED) => {
            let output_id = reader.read_u32()?;
            let logical_width = reader.read_u32()?;
            let logical_height = reader.read_u32()?;
            let refresh_millihz = reader.read_u32()?;
            Event::OutputModeChanged {
                output_id,
                logical_width,
                logical_height,
                refresh_millihz,
            }
        }
        (InterfaceId::Output, output_evt::REMOVED) => {
            let output_id = reader.read_u32()?;
            Event::OutputRemoved { output_id }
        }
        (InterfaceId::Output, output_evt::DONE) => {
            let output_id = reader.read_u32()?;
            Event::OutputDone { output_id }
        }
        (InterfaceId::FrameCredit, frame_credit_evt::CREDIT) => {
            let target_time = reader.read_u64()?;
            let interval_ns = reader.read_u64()?;
            Event::FrameCredit {
                target_time,
                interval_ns,
            }
        }
        (InterfaceId::PresentationFeedback, presentation_feedback_evt::PRESENTED) => {
            let commit_seq = reader.read_u64()?;
            let time = reader.read_u64()?;
            let trace = reader.read_u64()?;
            Event::PresentationPresented {
                commit_seq,
                time,
                trace,
            }
        }
        (InterfaceId::PresentationFeedback, presentation_feedback_evt::DISCARDED) => {
            let commit_seq = reader.read_u64()?;
            let trace = reader.read_u64()?;
            Event::PresentationDiscarded { commit_seq, trace }
        }
        (InterfaceId::ShellManager | InterfaceId::ShellSurface, op) => Event::Shell(
            decode_shell_event_body(interface, version, op, &mut reader)?,
        ),
        (
            InterfaceId::EmbeddedView
            | InterfaceId::Pointer
            | InterfaceId::Touch
            | InterfaceId::TextInput
            | InterfaceId::ImeSession,
            op,
        ) => Event::Reserved(decode_reserved_event_body(interface, op, &mut reader)?),
        _ => return Err(ViolationReason::UnknownOperation),
    };
    reader.finish()?;
    Ok(evt)
}

/// Validates `BufferDesc` fields for `Session.CreateBuffer` without allocating.
pub const fn validate_create_buffer_desc(
    width: u32,
    height: u32,
    stride: u32,
    format: kosmo_types::PixelFormat,
) -> Result<BufferDesc, crate::error::CallError> {
    match BufferDesc::new(width, height, stride, format) {
        Ok(desc) => Ok(desc),
        Err(_) => Err(crate::error::CallError::InvalidArgument),
    }
}

#[cfg(test)]
mod tests {
    use kosmo_types::{
        DamageRect, Epoch, FocusGen, HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet, MonoTime,
        NamedKey, PixelFormat,
    };

    use super::*;
    use crate::bounds::{
        C_E, C_R, DECODE_MAX_HEAP_ALLOC, FUZZ_MUTATED_FRAMES, FUZZ_RANDOM_BYTES, HEADER_LEN,
        MAX_DAMAGE, MAX_FRAME, MAX_INTERFACES, MAX_NESTING,
    };
    use crate::error::CallError;

    fn full_test_table() -> ObjectTable {
        let mut table = ObjectTable::with_session(1).unwrap();
        table
            .insert_client(ObjectId::new(2).unwrap(), InterfaceId::Buffer, 1)
            .unwrap();
        table
            .insert_client(ObjectId::new(3).unwrap(), InterfaceId::Surface, 1)
            .unwrap();
        table
            .insert_client(ObjectId::new(4).unwrap(), InterfaceId::AppView, 1)
            .unwrap();
        table
            .insert_client(ObjectId::new(5).unwrap(), InterfaceId::Seat, 1)
            .unwrap();
        table
            .insert_client(ObjectId::new(6).unwrap(), InterfaceId::Keyboard, 1)
            .unwrap();
        table
    }

    fn obj_for(iface: InterfaceId) -> ObjectId {
        match iface {
            InterfaceId::Session => ObjectId::SESSION,
            InterfaceId::Buffer => ObjectId::new(2).unwrap(),
            InterfaceId::Surface => ObjectId::new(3).unwrap(),
            InterfaceId::AppView => ObjectId::new(4).unwrap(),
            InterfaceId::Seat => ObjectId::new(5).unwrap(),
            InterfaceId::Keyboard => ObjectId::new(6).unwrap(),
            InterfaceId::ShellManager => ObjectId::new(7).unwrap(),
            InterfaceId::ShellSurface => ObjectId::new(8).unwrap(),
            _ => ObjectId::new(u32::from(iface.number())).unwrap(),
        }
    }

    fn assert_request_roundtrip(req: Request, expected_len: Option<usize>) {
        let table = full_test_table();
        let target = obj_for(req.interface());
        let mut buf = [0u8; MAX_FRAME];
        let len = encode_request(target, &req, &mut buf).unwrap();
        if let Some(exact) = expected_len {
            assert_eq!(len, exact);
        }
        let frame = &buf[..len];
        let decoded = decode_request(frame, &table).unwrap();
        assert_eq!(decoded.object, target);
        assert_eq!(decoded.request, req);

        // Canonical bijection: encode(decode(b)) == b
        let mut reencoded = [0u8; MAX_FRAME];
        let relen = encode_request(decoded.object, &decoded.request, &mut reencoded).unwrap();
        assert_eq!(&reencoded[..relen], frame);
    }

    fn assert_event_roundtrip(evt: Event, expected_len: Option<usize>) {
        let table = full_test_table();
        let source = obj_for(evt.interface());
        let mut buf = [0u8; MAX_FRAME];
        let len = encode_event(source, &evt, &mut buf).unwrap();
        if let Some(exact) = expected_len {
            assert_eq!(len, exact);
        }
        let frame = &buf[..len];
        let decoded = decode_event(frame, &table).unwrap();
        assert_eq!(decoded.object, source);
        assert_eq!(decoded.event, evt);

        // Canonical bijection: encode(decode(b)) == b
        let mut reencoded = [0u8; MAX_FRAME];
        let relen = encode_event(decoded.object, &decoded.event, &mut reencoded).unwrap();
        assert_eq!(&reencoded[..relen], frame);
    }

    #[test]
    fn roundtrip_m01_session_hello() {
        assert_request_roundtrip(
            Request::Hello {
                queued_before: 0,
                major: 0,
                session_version: 1,
            },
            Some(24),
        );
    }

    #[test]
    fn roundtrip_m02_session_welcome() {
        let mut full_ifaces = InterfaceList::new();
        for idx in 0..MAX_INTERFACES {
            let iface = InterfaceId::ALL[idx % InterfaceId::ALL.len()];
            full_ifaces
                .push(InterfaceOffer::new(iface, 1 + (idx as u32)).unwrap())
                .unwrap();
        }
        assert_event_roundtrip(
            Event::Welcome {
                epoch: Epoch::new(7),
                formats: FormatSet::ALL,
                output_width: 800,
                output_height: 480,
                session_version: 1,
                interfaces: full_ifaces,
            },
            Some(292),
        );
    }

    #[test]
    fn roundtrip_m03_session_reply() {
        assert_event_roundtrip(
            Event::Reply {
                status: ReplyStatus::Error(CallError::InvalidArgument),
                detail: 0,
            },
            Some(16),
        );
    }

    #[test]
    fn roundtrip_m04_session_bind() {
        assert_request_roundtrip(
            Request::Bind {
                queued_before: 2,
                interface: InterfaceId::Seat.number(),
                version: 1,
                new_id: ObjectId::new(10).unwrap(),
            },
            Some(28),
        );
    }

    #[test]
    fn roundtrip_m05_session_create_buffer() {
        assert_request_roundtrip(
            Request::CreateBuffer {
                queued_before: 3,
                new_id: ObjectId::new(10).unwrap(),
                version: 1,
                width: 800,
                height: 480,
                stride: 3_200,
                format: PixelFormat::Rgba8Premul,
            },
            Some(40),
        );
    }

    #[test]
    fn roundtrip_m06_session_create_surface() {
        assert_request_roundtrip(
            Request::CreateSurface {
                queued_before: 4,
                new_id: ObjectId::new(10).unwrap(),
                version: 1,
            },
            Some(24),
        );
    }

    #[test]
    fn roundtrip_m07_session_create_app_view() {
        assert_request_roundtrip(
            Request::CreateAppView {
                queued_before: 5,
                new_id: ObjectId::new(10).unwrap(),
                version: 1,
                surface: ObjectId::new(3).unwrap(),
            },
            Some(28),
        );
    }

    #[test]
    fn roundtrip_m08_session_ping() {
        assert_event_roundtrip(Event::Ping { serial: 99 }, Some(12));
    }

    #[test]
    fn roundtrip_m09_session_pong() {
        assert_request_roundtrip(Request::Pong { serial: 42 }, Some(12));
    }

    #[test]
    fn roundtrip_m10_session_violation() {
        assert_event_roundtrip(
            Event::Violation {
                reason: ViolationReason::OutOfRange,
                opcode: 2,
                object: 0,
            },
            Some(20),
        );
    }

    #[test]
    fn roundtrip_m11_buffer_destroy() {
        assert_request_roundtrip(Request::BufferDestroy, Some(8));
    }

    #[test]
    fn roundtrip_m12_buffer_released() {
        assert_event_roundtrip(Event::BufferReleased { commit_seq: 1234 }, Some(16));
    }

    #[test]
    fn roundtrip_m13_surface_commit_empty_and_multi_rect() {
        let buf_id = ObjectId::new(2).unwrap();
        assert_request_roundtrip(
            Request::SurfaceCommit {
                seq: 1,
                buffer: buf_id,
                damage: DamageRectList::new(),
            },
            Some(24),
        );
        let mut max_damage = DamageRectList::new();
        for i in 0..MAX_DAMAGE {
            max_damage
                .push(RawDamageRect::from(
                    DamageRect::new(i as u32 * 4, 0, 4, 8).unwrap(),
                ))
                .unwrap();
        }
        assert_request_roundtrip(
            Request::SurfaceCommit {
                seq: 2,
                buffer: buf_id,
                damage: max_damage,
            },
            Some(280),
        );
    }

    #[test]
    fn roundtrip_m14_surface_destroy() {
        assert_request_roundtrip(Request::SurfaceDestroy, Some(8));
    }

    #[test]
    fn roundtrip_m15_app_view_configure() {
        assert_event_roundtrip(
            Event::AppViewConfigure {
                width: 800,
                height: 480,
            },
            Some(16),
        );
    }

    #[test]
    fn roundtrip_m16_app_view_destroy() {
        assert_request_roundtrip(Request::AppViewDestroy, Some(8));
    }

    #[test]
    fn roundtrip_m17_seat_get_keyboard() {
        assert_request_roundtrip(
            Request::SeatGetKeyboard {
                queued_before: 6,
                new_id: ObjectId::new(10).unwrap(),
                version: 1,
            },
            Some(24),
        );
    }

    #[test]
    fn roundtrip_m18_seat_destroy() {
        assert_request_roundtrip(Request::SeatDestroy, Some(8));
    }

    #[test]
    fn roundtrip_m19_keyboard_enter() {
        assert_event_roundtrip(
            Event::KeyboardEnter {
                surface: ObjectId::new(3).unwrap(),
                epoch: Epoch::new(1),
                focus_gen: FocusGen::new(3),
            },
            Some(28),
        );
    }

    #[test]
    fn roundtrip_m20_keyboard_leave() {
        assert_event_roundtrip(
            Event::KeyboardLeave {
                surface: ObjectId::new(3).unwrap(),
                epoch: Epoch::new(1),
                focus_gen: FocusGen::new(4),
            },
            Some(28),
        );
    }

    #[test]
    fn roundtrip_m21_keyboard_key() {
        let surf = ObjectId::new(3).unwrap();
        assert_event_roundtrip(
            Event::KeyboardKey {
                surface: surf,
                epoch: Epoch::new(1),
                focus_gen: FocusGen::new(5),
                event: KeyEvent {
                    usage: HidUsage::new(0x07, 0x04),
                    meaning: KeyMeaning::Char('a'),
                    mods: ModSet::from_bits(0x0201),
                    action: KeyAction::Press,
                    time: MonoTime::from_nanos(1_000_000),
                    synthetic: false,
                },
            },
            Some(64),
        );
        assert_event_roundtrip(
            Event::KeyboardKey {
                surface: surf,
                epoch: Epoch::new(2),
                focus_gen: FocusGen::new(6),
                event: KeyEvent {
                    usage: HidUsage::new(0x07, 0xE7),
                    meaning: KeyMeaning::Named(NamedKey::MOD_GUI),
                    mods: ModSet::EMPTY,
                    action: KeyAction::Release,
                    time: MonoTime::from_nanos(2_000_000),
                    synthetic: true,
                },
            },
            Some(64),
        );
    }

    #[test]
    fn roundtrip_m22_keyboard_overflow() {
        assert_event_roundtrip(Event::KeyboardOverflow, Some(8));
    }

    #[test]
    fn roundtrip_m23_keyboard_destroy() {
        assert_request_roundtrip(Request::KeyboardDestroy, Some(8));
    }

    #[test]
    fn constants_and_reserved_interfaces_match_contract() {
        assert_eq!(MAX_FRAME, 512);
        assert_eq!(MAX_DAMAGE, 16);
        assert_eq!(MAX_INTERFACES, 32);
        assert_eq!(MAX_NESTING, 1);
        assert_eq!(C_E, 64);
        assert_eq!(C_R, 64);
        assert_eq!(DECODE_MAX_HEAP_ALLOC, 0);
        assert_eq!(FUZZ_RANDOM_BYTES, 10_000);
        assert_eq!(FUZZ_MUTATED_FRAMES, 1_000);

        assert_eq!(InterfaceId::ALL.len(), 6);
        assert_eq!(InterfaceId::ALL_V0.len(), 19);
        for reserved in [7u16, 8, 9, 10, 11, 17] {
            assert!(InterfaceId::is_reserved_core_slot(reserved));
            let parsed = InterfaceId::from_raw(reserved).unwrap();
            assert!(parsed.is_reserved());
            assert_eq!(
                InterfaceId::from_active_raw(reserved),
                Err(ViolationReason::OutOfRange)
            );
        }
        for active_v2 in 12u16..=16 {
            assert!(!InterfaceId::is_reserved_core_slot(active_v2));
            assert!(InterfaceId::from_active_raw(active_v2).is_ok());
        }
        assert!(InterfaceId::is_shell_extension(0x0100));
        assert_eq!(InterfaceId::from_raw(0x0100), Ok(InterfaceId::ShellManager));
        assert_eq!(InterfaceId::from_raw(0x0101), Ok(InterfaceId::ShellSurface));
        assert_eq!(
            InterfaceId::from_raw(0x0102),
            Err(ViolationReason::OutOfRange)
        );
        assert_eq!(
            InterfaceId::from_raw(0x01FF),
            Err(ViolationReason::OutOfRange)
        );
    }

    #[test]
    fn create_buffer_and_memory_object_attachment_validation() {
        assert!(validate_create_buffer_desc(800, 480, 3_200, PixelFormat::Rgba8Premul).is_ok());
        assert_eq!(
            validate_create_buffer_desc(0, 480, 3_200, PixelFormat::Rgba8Premul),
            Err(CallError::InvalidArgument)
        );
        assert_eq!(
            validate_create_buffer_desc(8_193, 1, 32_772, PixelFormat::Rgba8Premul),
            Err(CallError::InvalidArgument)
        );
        assert_eq!(
            validate_create_buffer_desc(100, 10, 399, PixelFormat::Rgba8Premul),
            Err(CallError::InvalidArgument)
        );
        assert_eq!(
            validate_create_buffer_desc(1, 4_096, 16_385, PixelFormat::Rgb565),
            Err(CallError::InvalidArgument)
        );
        assert_eq!(pixel_format_from_wire(0), Err(ViolationReason::OutOfRange));
        assert_eq!(pixel_format_from_wire(5), Err(ViolationReason::OutOfRange));

        let id10 = ObjectId::new(10).unwrap();
        let surf = ObjectId::new(3).unwrap();
        let create_buf = Request::CreateBuffer {
            queued_before: 0,
            new_id: id10,
            version: 1,
            width: 10,
            height: 10,
            stride: 40,
            format: PixelFormat::Rgba8Premul,
        };
        assert_eq!(create_buf.validate_memory_objects(1), Ok(()));
        assert_eq!(
            create_buf.validate_memory_objects(0),
            Err(CallError::InvalidArgument)
        );
        assert_eq!(
            create_buf.validate_memory_objects(2),
            Err(CallError::InvalidArgument)
        );

        let non_buffer_calls = [
            Request::Hello {
                queued_before: 0,
                major: 0,
                session_version: 1,
            },
            Request::Bind {
                queued_before: 0,
                interface: 5,
                version: 1,
                new_id: id10,
            },
            Request::CreateSurface {
                queued_before: 0,
                new_id: id10,
                version: 1,
            },
            Request::CreateAppView {
                queued_before: 0,
                new_id: id10,
                version: 1,
                surface: surf,
            },
            Request::SeatGetKeyboard {
                queued_before: 0,
                new_id: id10,
                version: 1,
            },
        ];
        for req in non_buffer_calls {
            assert_eq!(req.validate_memory_objects(0), Ok(()));
            assert_eq!(
                req.validate_memory_objects(1),
                Err(CallError::InvalidArgument)
            );
        }
    }

    #[test]
    fn keyboard_key_synthetic_and_range_checks() {
        let table = full_test_table();
        let kb = ObjectId::new(6).unwrap();
        let surf = ObjectId::new(3).unwrap();

        let make_key_bytes = |action_word: u32, synthetic_word: u32, mods_word: u32| {
            let mut buf = [0u8; 64];
            let ok_evt = Event::KeyboardKey {
                surface: surf,
                epoch: Epoch::new(1),
                focus_gen: FocusGen::new(1),
                event: KeyEvent {
                    usage: HidUsage::new(0x07, 0x04),
                    meaning: KeyMeaning::Named(NamedKey::LEFT),
                    mods: ModSet::EMPTY,
                    action: KeyAction::Release,
                    time: MonoTime::from_nanos(50),
                    synthetic: true,
                },
            };
            encode_event(kb, &ok_evt, &mut buf).unwrap();
            buf[44..48].copy_from_slice(&mods_word.to_le_bytes());
            buf[48..52].copy_from_slice(&action_word.to_le_bytes());
            buf[52..56].copy_from_slice(&synthetic_word.to_le_bytes());
            buf
        };

        // synthetic=1 with Release(1) is valid
        assert!(decode_event(&make_key_bytes(1, 1, 0), &table).is_ok());

        // synthetic=1 with Press(0), Repeat(2), LongPress(3) => OutOfRange(66)
        for action in [0, 2, 3] {
            assert_eq!(
                decode_event(&make_key_bytes(action, 1, 0), &table),
                Err(ViolationReason::OutOfRange)
            );
        }

        // synthetic=2 => OutOfRange(66)
        assert_eq!(
            decode_event(&make_key_bytes(1, 2, 0), &table),
            Err(ViolationReason::OutOfRange)
        );

        // reserved mods bit => OutOfRange(66)
        assert_eq!(
            decode_event(&make_key_bytes(1, 0, 0x4000), &table),
            Err(ViolationReason::OutOfRange)
        );

        // encode_event rejects synthetic=true with Press, Repeat, and LongPress
        let mut encode_buf = [0u8; MAX_FRAME];
        for bad_action in [KeyAction::Press, KeyAction::Repeat, KeyAction::LongPress] {
            let bad_evt = Event::KeyboardKey {
                surface: surf,
                epoch: Epoch::new(1),
                focus_gen: FocusGen::new(1),
                event: KeyEvent {
                    usage: HidUsage::new(0x07, 0x04),
                    meaning: KeyMeaning::Named(NamedKey::LEFT),
                    mods: ModSet::EMPTY,
                    action: bad_action,
                    time: MonoTime::from_nanos(50),
                    synthetic: true,
                },
            };
            assert_eq!(
                encode_event(kb, &bad_evt, &mut encode_buf),
                Err(EncodeError::InvalidField(ViolationReason::OutOfRange))
            );
        }
    }

    #[test]
    fn commit_drops_empty_rects_when_applied_to_damage() {
        let mut list = DamageRectList::new();
        list.push(RawDamageRect::new(0, 0, 0, 10)).unwrap();
        list.push(RawDamageRect::new(5, 5, 20, 20)).unwrap();
        let buffer = BufferDesc::new(16, 16, 64, PixelFormat::Rgba8Premul).unwrap();
        let damage = list.to_damage(buffer);
        assert_eq!(damage.rects(), [DamageRect::new(5, 5, 11, 11).unwrap()]);
    }

    #[test]
    fn negative_wire_cases_return_distinct_errors_without_panic() {
        let table = full_test_table();

        // Truncated(64): < 8 bytes, shorter than declared length, truncated body
        assert_eq!(
            decode_request(&[1, 0, 0], &table),
            Err(ViolationReason::Truncated)
        );
        let mut short_body = [0u8; 16];
        FrameHeader {
            object: 1,
            opcode: session_req::HELLO,
            length: 24,
        }
        .write(&mut short_body)
        .unwrap();
        assert_eq!(
            decode_request(&short_body, &table),
            Err(ViolationReason::Truncated)
        );

        // TooLong(65): length > MAX_FRAME, trailing bytes, segment count > bound
        let mut over_max = [0u8; 516];
        FrameHeader {
            object: 1,
            opcode: session_req::PONG,
            length: 516,
        }
        .write(&mut over_max)
        .unwrap();
        assert_eq!(
            decode_request(&over_max, &table),
            Err(ViolationReason::TooLong)
        );
        assert_eq!(
            decode_request(&over_max[..HEADER_LEN], &table),
            Err(ViolationReason::TooLong)
        );

        let mut trailing = [0u8; 16];
        FrameHeader {
            object: 1,
            opcode: session_req::PONG,
            length: 16,
        }
        .write(&mut trailing)
        .unwrap();
        assert_eq!(
            decode_request(&trailing, &table),
            Err(ViolationReason::TooLong)
        );

        // Surface.Commit with damage count = 17 (> MAX_DAMAGE), full-length frame (296 bytes)
        let mut commit_over = [0u8; 296];
        FrameHeader {
            object: 3,
            opcode: surface_req::COMMIT,
            length: 296,
        }
        .write(&mut commit_over)
        .unwrap();
        commit_over[8..16].copy_from_slice(&1u64.to_le_bytes()); // seq
        commit_over[16..20].copy_from_slice(&2u32.to_le_bytes()); // buffer
        commit_over[20..24].copy_from_slice(&17u32.to_le_bytes()); // count > MAX_DAMAGE
        assert_eq!(
            decode_request(&commit_over, &table),
            Err(ViolationReason::TooLong)
        );

        // Surface.Commit with damage count = 17 and count-only body (24 bytes): TooLong before Truncated
        let mut commit_count_only = [0u8; 24];
        FrameHeader {
            object: 3,
            opcode: surface_req::COMMIT,
            length: 24,
        }
        .write(&mut commit_count_only)
        .unwrap();
        commit_count_only[8..16].copy_from_slice(&1u64.to_le_bytes());
        commit_count_only[16..20].copy_from_slice(&2u32.to_le_bytes());
        commit_count_only[20..24].copy_from_slice(&17u32.to_le_bytes());
        assert_eq!(
            decode_request(&commit_count_only, &table),
            Err(ViolationReason::TooLong)
        );

        // Session.Welcome with interfaces count = 33 (> MAX_INTERFACES), full-length (300 bytes)
        let mut welcome_over = [0u8; 300];
        FrameHeader {
            object: 1,
            opcode: session_evt::WELCOME,
            length: 300,
        }
        .write(&mut welcome_over)
        .unwrap();
        welcome_over[8..16].copy_from_slice(&1u64.to_le_bytes()); // epoch
        welcome_over[16..20].copy_from_slice(&FormatSet::ALL.bits().to_le_bytes());
        welcome_over[20..24].copy_from_slice(&800u32.to_le_bytes());
        welcome_over[24..28].copy_from_slice(&480u32.to_le_bytes());
        welcome_over[28..32].copy_from_slice(&1u32.to_le_bytes()); // session_version
        welcome_over[32..36].copy_from_slice(&33u32.to_le_bytes()); // count > MAX_INTERFACES
        assert_eq!(
            decode_event(&welcome_over, &table),
            Err(ViolationReason::TooLong)
        );

        // OutOfRange(66): unaligned length, nonzero high bits, zero version
        let mut unaligned = [0u8; 10];
        FrameHeader {
            object: 1,
            opcode: session_req::PONG,
            length: 10,
        }
        .write(&mut unaligned)
        .unwrap();
        assert_eq!(
            decode_request(&unaligned, &table),
            Err(ViolationReason::OutOfRange)
        );

        let mut bad_hello = [0u8; 24];
        FrameHeader {
            object: 1,
            opcode: session_req::HELLO,
            length: 24,
        }
        .write(&mut bad_hello)
        .unwrap();
        bad_hello[16..20].copy_from_slice(&0x0001_0000u32.to_le_bytes()); // nonzero high bits for major: u16
        bad_hello[20..24].copy_from_slice(&1u32.to_le_bytes());
        assert_eq!(
            decode_request(&bad_hello, &table),
            Err(ViolationReason::OutOfRange)
        );

        // UnknownObject(68): object 0 or unknown/destroyed object
        let mut obj_zero = [0u8; 8];
        FrameHeader {
            object: 0,
            opcode: 0,
            length: 8,
        }
        .write(&mut obj_zero)
        .unwrap();
        assert_eq!(
            decode_request(&obj_zero, &table),
            Err(ViolationReason::UnknownObject)
        );
        let mut obj_missing = [0u8; 8];
        FrameHeader {
            object: 99,
            opcode: 0,
            length: 8,
        }
        .write(&mut obj_missing)
        .unwrap();
        assert_eq!(
            decode_request(&obj_missing, &table),
            Err(ViolationReason::UnknownObject)
        );

        // UnknownOperation(67)
        let mut bad_op = [0u8; 8];
        FrameHeader {
            object: 1,
            opcode: 99,
            length: 8,
        }
        .write(&mut bad_op)
        .unwrap();
        assert_eq!(
            decode_request(&bad_op, &table),
            Err(ViolationReason::UnknownOperation)
        );
        let _ = HEADER_LEN;
    }
}
