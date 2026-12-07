//! Typed definitions for protocol v0 messages across the 6 core interfaces
//! (23 core messages) and the 2-object privileged shell extension (11 messages
//! wrapped via [`Request::Shell`] and [`Event::Shell`]).

use kosmo_types::{
    BufferDesc, Epoch, FocusGen, HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet, MonoTime,
    NamedKey, PixelFormat,
};

use crate::bounds::{MAX_KEYBOARD_V1_NAMED_KEY, MOD_RESERVED_MASK};
use crate::error::{CallError, ReplyStatus, ViolationReason};
use crate::shell_ext::{ShellEvent, ShellRequest};
use crate::types::{
    DamageRectList, DeliveryPath, Direction, FormatSet, InterfaceId, InterfaceList, ObjectId,
};

/// Request opcodes for [`InterfaceId::Session`] (`0..=5`).
pub mod session_req {
    pub const HELLO: u16 = 0;
    pub const BIND: u16 = 1;
    pub const CREATE_BUFFER: u16 = 2;
    pub const CREATE_SURFACE: u16 = 3;
    pub const CREATE_APP_VIEW: u16 = 4;
    pub const PONG: u16 = 5;
}

/// Event opcodes for [`InterfaceId::Session`] (`0..=3`).
pub mod session_evt {
    pub const WELCOME: u16 = 0;
    pub const REPLY: u16 = 1;
    pub const PING: u16 = 2;
    pub const VIOLATION: u16 = 3;
}

/// Request opcodes for [`InterfaceId::Buffer`] (`0`).
pub mod buffer_req {
    pub const DESTROY: u16 = 0;
}

/// Event opcodes for [`InterfaceId::Buffer`] (`0`).
pub mod buffer_evt {
    pub const RELEASED: u16 = 0;
}

/// Request opcodes for [`InterfaceId::Surface`] (`0..=1`).
pub mod surface_req {
    pub const COMMIT: u16 = 0;
    pub const DESTROY: u16 = 1;
}

/// Request opcodes for [`InterfaceId::AppView`] (`0`).
pub mod app_view_req {
    pub const DESTROY: u16 = 0;
}

/// Event opcodes for [`InterfaceId::AppView`] (`0`).
pub mod app_view_evt {
    pub const CONFIGURE: u16 = 0;
}

/// Request opcodes for [`InterfaceId::Seat`] (`0..=1`).
pub mod seat_req {
    pub const GET_KEYBOARD: u16 = 0;
    pub const DESTROY: u16 = 1;
}

/// Request opcodes for [`InterfaceId::Keyboard`] (`0`).
pub mod keyboard_req {
    pub const DESTROY: u16 = 0;
}

/// Event opcodes for [`InterfaceId::Keyboard`] (`0..=3`).
pub mod keyboard_evt {
    pub const ENTER: u16 = 0;
    pub const LEAVE: u16 = 1;
    pub const KEY: u16 = 2;
    pub const OVERFLOW: u16 = 3;
}

/// Client-to-server request payloads in v0 (13 core requests plus [`Request::Shell`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(
    clippy::large_enum_variant,
    reason = "inline fixed-capacity damage array keeps Request Copy and zero-allocation"
)]
pub enum Request {
    /// `Session.Hello` (Call, opcode 0).
    Hello {
        queued_before: u64,
        major: u16,
        session_version: u32,
    },
    /// `Session.Bind` (Call, opcode 1).
    Bind {
        queued_before: u64,
        interface: u16,
        version: u32,
        new_id: ObjectId,
    },
    /// `Session.CreateBuffer` (Call, opcode 2; memory object attached by transport).
    CreateBuffer {
        queued_before: u64,
        new_id: ObjectId,
        version: u32,
        width: u32,
        height: u32,
        stride: u32,
        format: PixelFormat,
    },
    /// `Session.CreateSurface` (Call, opcode 3).
    CreateSurface {
        queued_before: u64,
        new_id: ObjectId,
        version: u32,
    },
    /// `Session.CreateAppView` (Call, opcode 4).
    CreateAppView {
        queued_before: u64,
        new_id: ObjectId,
        version: u32,
        surface: ObjectId,
    },
    /// `Session.Pong` (Queued, opcode 5).
    Pong { serial: u32 },
    /// `Buffer.Destroy` (Queued, opcode 0).
    BufferDestroy,
    /// `Surface.Commit` (Queued, opcode 0).
    SurfaceCommit {
        seq: u64,
        buffer: ObjectId,
        damage: DamageRectList,
    },
    /// `Surface.Destroy` (Queued, opcode 1).
    SurfaceDestroy,
    /// `AppView.Destroy` (Queued, opcode 0).
    AppViewDestroy,
    /// `Seat.GetKeyboard` (Call, opcode 0).
    SeatGetKeyboard {
        queued_before: u64,
        new_id: ObjectId,
        version: u32,
    },
    /// `Seat.Destroy` (Queued, opcode 1).
    SeatDestroy,
    /// `Keyboard.Destroy` (Queued, opcode 0).
    KeyboardDestroy,
    /// Privileged shell-extension request (`ShellManager` or `ShellSurface`).
    Shell(ShellRequest),
}

impl Request {
    /// Target interface of this request.
    pub const fn interface(&self) -> InterfaceId {
        match self {
            Request::Hello { .. }
            | Request::Bind { .. }
            | Request::CreateBuffer { .. }
            | Request::CreateSurface { .. }
            | Request::CreateAppView { .. }
            | Request::Pong { .. } => InterfaceId::Session,
            Request::BufferDestroy => InterfaceId::Buffer,
            Request::SurfaceCommit { .. } | Request::SurfaceDestroy => InterfaceId::Surface,
            Request::AppViewDestroy => InterfaceId::AppView,
            Request::SeatGetKeyboard { .. } | Request::SeatDestroy => InterfaceId::Seat,
            Request::KeyboardDestroy => InterfaceId::Keyboard,
            Request::Shell(req) => req.interface(),
        }
    }

    /// Request opcode within [`Self::interface`].
    pub const fn opcode(&self) -> u16 {
        match self {
            Request::Hello { .. } => session_req::HELLO,
            Request::Bind { .. } => session_req::BIND,
            Request::CreateBuffer { .. } => session_req::CREATE_BUFFER,
            Request::CreateSurface { .. } => session_req::CREATE_SURFACE,
            Request::CreateAppView { .. } => session_req::CREATE_APP_VIEW,
            Request::Pong { .. } => session_req::PONG,
            Request::BufferDestroy => buffer_req::DESTROY,
            Request::SurfaceCommit { .. } => surface_req::COMMIT,
            Request::SurfaceDestroy => surface_req::DESTROY,
            Request::AppViewDestroy => app_view_req::DESTROY,
            Request::SeatGetKeyboard { .. } => seat_req::GET_KEYBOARD,
            Request::SeatDestroy => seat_req::DESTROY,
            Request::KeyboardDestroy => keyboard_req::DESTROY,
            Request::Shell(req) => req.opcode(),
        }
    }

    /// Delivery path (`Call` or `Queued`).
    pub const fn path(&self) -> DeliveryPath {
        match self {
            Request::Hello { .. }
            | Request::Bind { .. }
            | Request::CreateBuffer { .. }
            | Request::CreateSurface { .. }
            | Request::CreateAppView { .. }
            | Request::SeatGetKeyboard { .. } => DeliveryPath::Call,
            Request::Pong { .. }
            | Request::BufferDestroy
            | Request::SurfaceCommit { .. }
            | Request::SurfaceDestroy
            | Request::AppViewDestroy
            | Request::SeatDestroy
            | Request::KeyboardDestroy => DeliveryPath::Queued,
            Request::Shell(req) => req.path(),
        }
    }

    /// Whether this request is a synchronous `Call`.
    pub const fn is_call(&self) -> bool {
        matches!(self.path(), DeliveryPath::Call)
    }

    /// Validates `CreateBuffer` fields using [`BufferDesc::new`], mapping any invalid
    /// dimension, stride, or byte-size check to [`CallError::InvalidArgument`].
    pub const fn buffer_desc(&self) -> Option<Result<BufferDesc, CallError>> {
        match *self {
            Request::CreateBuffer {
                width,
                height,
                stride,
                format,
                ..
            } => match BufferDesc::new(width, height, stride, format) {
                Ok(desc) => Some(Ok(desc)),
                Err(_) => Some(Err(CallError::InvalidArgument)),
            },
            _ => None,
        }
    }

    /// Validates the transport memory-object attachment rule for a request.
    ///
    /// Only `Session.CreateBuffer` accepts an attached memory object (and requires
    /// exactly one). Any other call or queued request with an attached memory object
    /// is rejected with [`CallError::InvalidArgument`].
    pub const fn validate_memory_objects(&self, attached: usize) -> Result<(), CallError> {
        match self {
            Request::CreateBuffer { .. } => {
                if attached == 1 {
                    Ok(())
                } else {
                    Err(CallError::InvalidArgument)
                }
            }
            _ => {
                if attached == 0 {
                    Ok(())
                } else {
                    Err(CallError::InvalidArgument)
                }
            }
        }
    }
}

/// Server-to-client event payloads in v0 (10 core events plus [`Event::Shell`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(
    clippy::large_enum_variant,
    reason = "inline fixed-capacity interface list keeps Event Copy and zero-allocation"
)]
pub enum Event {
    /// `Session.Welcome` (Reply to `Hello`, opcode 0).
    Welcome {
        epoch: Epoch,
        formats: FormatSet,
        output_width: u32,
        output_height: u32,
        session_version: u32,
        interfaces: InterfaceList,
    },
    /// `Session.Reply` (Reply to other calls, opcode 1).
    Reply { status: ReplyStatus, detail: u32 },
    /// `Session.Ping` (Ordinary event, opcode 2).
    Ping { serial: u32 },
    /// `Session.Violation` (Reserved event, opcode 3).
    Violation {
        reason: ViolationReason,
        opcode: u16,
        object: u32,
    },
    /// `Buffer.Released` (Reserved event, opcode 0).
    BufferReleased { commit_seq: u64 },
    /// `AppView.Configure` (Ordinary event, opcode 0).
    AppViewConfigure { width: u32, height: u32 },
    /// `Keyboard.Enter` (Ordinary event, opcode 0).
    KeyboardEnter {
        surface: ObjectId,
        epoch: Epoch,
        focus_gen: FocusGen,
    },
    /// `Keyboard.Leave` (Ordinary event, opcode 1).
    KeyboardLeave {
        surface: ObjectId,
        epoch: Epoch,
        focus_gen: FocusGen,
    },
    /// `Keyboard.Key` (Ordinary event, opcode 2).
    KeyboardKey {
        surface: ObjectId,
        epoch: Epoch,
        focus_gen: FocusGen,
        event: KeyEvent,
    },
    /// `Keyboard.Overflow` (Reserved event, opcode 3).
    KeyboardOverflow,
    /// Privileged shell-extension event (`ShellManager` or `ShellSurface`).
    Shell(ShellEvent),
}

impl Event {
    /// Source interface of this event.
    pub const fn interface(&self) -> InterfaceId {
        match self {
            Event::Welcome { .. }
            | Event::Reply { .. }
            | Event::Ping { .. }
            | Event::Violation { .. } => InterfaceId::Session,
            Event::BufferReleased { .. } => InterfaceId::Buffer,
            Event::AppViewConfigure { .. } => InterfaceId::AppView,
            Event::KeyboardEnter { .. }
            | Event::KeyboardLeave { .. }
            | Event::KeyboardKey { .. }
            | Event::KeyboardOverflow => InterfaceId::Keyboard,
            Event::Shell(evt) => evt.interface(),
        }
    }

    /// Event opcode within [`Self::interface`].
    pub const fn opcode(&self) -> u16 {
        match self {
            Event::Welcome { .. } => session_evt::WELCOME,
            Event::Reply { .. } => session_evt::REPLY,
            Event::Ping { .. } => session_evt::PING,
            Event::Violation { .. } => session_evt::VIOLATION,
            Event::BufferReleased { .. } => buffer_evt::RELEASED,
            Event::AppViewConfigure { .. } => app_view_evt::CONFIGURE,
            Event::KeyboardEnter { .. } => keyboard_evt::ENTER,
            Event::KeyboardLeave { .. } => keyboard_evt::LEAVE,
            Event::KeyboardKey { .. } => keyboard_evt::KEY,
            Event::KeyboardOverflow => keyboard_evt::OVERFLOW,
            Event::Shell(evt) => evt.opcode(),
        }
    }

    /// Delivery path (`Reply`, `Event`, or `EventReserved`).
    pub const fn path(&self) -> DeliveryPath {
        match self {
            Event::Welcome { .. } | Event::Reply { .. } => DeliveryPath::Reply,
            Event::Ping { .. }
            | Event::AppViewConfigure { .. }
            | Event::KeyboardEnter { .. }
            | Event::KeyboardLeave { .. }
            | Event::KeyboardKey { .. } => DeliveryPath::Event,
            Event::Violation { .. } | Event::BufferReleased { .. } | Event::KeyboardOverflow => {
                DeliveryPath::EventReserved
            }
            Event::Shell(evt) => evt.path(),
        }
    }
}

/// Unified protocol message (23 core messages plus 11 privileged shell-extension messages).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Message {
    /// Client-to-server request.
    Request(Request),
    /// Server-to-client event.
    Event(Event),
}

impl Message {
    /// Target or source interface.
    pub const fn interface(&self) -> InterfaceId {
        match self {
            Message::Request(req) => req.interface(),
            Message::Event(evt) => evt.interface(),
        }
    }

    /// Message direction.
    pub const fn direction(&self) -> Direction {
        match self {
            Message::Request(_) => Direction::Request,
            Message::Event(_) => Direction::Event,
        }
    }

    /// Opcode within `(interface, direction)`.
    pub const fn opcode(&self) -> u16 {
        match self {
            Message::Request(req) => req.opcode(),
            Message::Event(evt) => evt.opcode(),
        }
    }

    /// Delivery path.
    pub const fn path(&self) -> DeliveryPath {
        match self {
            Message::Request(req) => req.path(),
            Message::Event(evt) => evt.path(),
        }
    }
}

/// A decoded client-to-server request paired with its target object ID and object version.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DecodedRequest {
    /// Target object from the frame header.
    pub object: ObjectId,
    /// Negotiated version of `object` from the session's object table.
    pub version: u32,
    /// Decoded request payload.
    pub request: Request,
}

/// A decoded server-to-client event paired with its source object ID and object version.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DecodedEvent {
    /// Source object from the frame header.
    pub object: ObjectId,
    /// Negotiated version of `object` from the session's object table.
    pub version: u32,
    /// Decoded event payload.
    pub event: Event,
}

/// Validates a `KeyEvent` against `Keyboard` version rules before wire encoding or after decoding.
pub(crate) fn validate_key_event(event: &KeyEvent, _version: u32) -> Result<(), ViolationReason> {
    if event.synthetic && event.action != KeyAction::Release {
        return Err(ViolationReason::OutOfRange);
    }
    if event.mods.bits() & MOD_RESERVED_MASK != 0 {
        return Err(ViolationReason::OutOfRange);
    }
    if let KeyMeaning::Named(named) = event.meaning {
        let num = named.number();
        if num == 0 || num > MAX_KEYBOARD_V1_NAMED_KEY {
            return Err(ViolationReason::OutOfRange);
        }
    }
    // Exhaustive check on KeyAction wire mapping.
    match event.action {
        KeyAction::Press | KeyAction::Release | KeyAction::Repeat | KeyAction::LongPress => Ok(()),
        _ => Err(ViolationReason::OutOfRange),
    }
}

/// Helper to build a `KeyEvent` from validated wire fields.
#[allow(
    clippy::too_many_arguments,
    reason = "maps the flat wire fields of Keyboard.Key directly into kosmo_types::KeyEvent"
)]
pub(crate) fn build_key_event(
    usage_page: u16,
    usage_id: u16,
    meaning_kind: u16,
    meaning_value: u32,
    mods: u16,
    action: u8,
    synthetic: bool,
    time_nanos: u64,
    version: u32,
) -> Result<KeyEvent, ViolationReason> {
    let meaning = match meaning_kind {
        1 => {
            let ch = char::from_u32(meaning_value).ok_or(ViolationReason::OutOfRange)?;
            KeyMeaning::Char(ch)
        }
        2 => {
            if meaning_value > u32::from(u16::MAX) {
                return Err(ViolationReason::OutOfRange);
            }
            let num = meaning_value as u16;
            if num == 0 || num > MAX_KEYBOARD_V1_NAMED_KEY {
                return Err(ViolationReason::OutOfRange);
            }
            KeyMeaning::Named(NamedKey::new(num))
        }
        _ => return Err(ViolationReason::OutOfRange),
    };
    let action = crate::types::key_action_from_wire(action)?;
    if mods & MOD_RESERVED_MASK != 0 {
        return Err(ViolationReason::OutOfRange);
    }
    let event = KeyEvent {
        usage: HidUsage::new(usage_page, usage_id),
        meaning,
        mods: ModSet::from_bits(mods),
        action,
        time: MonoTime::from_nanos(time_nanos),
        synthetic,
    };
    validate_key_event(&event, version)?;
    Ok(event)
}
