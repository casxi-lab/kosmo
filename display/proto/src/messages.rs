//! Typed definitions for protocol v0 messages across all 11 active core
//! interfaces (`1..=6` and `12..=16`), the 2-object privileged shell extension
//! (`0x0100..=0x0101`), and the 5 reserved core skeleton interfaces (`7..=11`).

use kosmo_types::{
    BufferDesc, Epoch, FocusGen, HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet, MonoTime,
    NamedKey, PixelFormat,
};

use crate::bounds::{MAX_KEYBOARD_V1_NAMED_KEY, MAX_KEYBOARD_V2_NAMED_KEY, MOD_RESERVED_MASK};
use crate::error::{CallError, ReplyStatus, ViolationReason};
use crate::reserved::{ReservedEvent, ReservedRequest};
use crate::shell_ext::{ShellEvent, ShellRequest};
use crate::types::{
    ClipboardPayload, ClipboardTypeList, ClipboardTypeTag, DamageRectList, DeliveryPath, Direction,
    FormatSet, InterfaceId, InterfaceList, ObjectId, OutputTransform, SeatCapabilities,
};

/// Request opcodes for [`InterfaceId::Session`] (`0..=5` in v1, `6..=7` in v2).
pub mod session_req {
    pub const HELLO: u16 = 0;
    pub const BIND: u16 = 1;
    pub const CREATE_BUFFER: u16 = 2;
    pub const CREATE_SURFACE: u16 = 3;
    pub const CREATE_APP_VIEW: u16 = 4;
    pub const PONG: u16 = 5;
    pub const CREATE_POPUP: u16 = 6;
    pub const CREATE_DIALOG: u16 = 7;
}

/// Event opcodes for [`InterfaceId::Session`] (`0..=3` in v1, `4` in v2).
pub mod session_evt {
    pub const WELCOME: u16 = 0;
    pub const REPLY: u16 = 1;
    pub const PING: u16 = 2;
    pub const VIOLATION: u16 = 3;
    pub const LOST: u16 = 4;
}

/// Request opcodes for [`InterfaceId::Buffer`] (`0`).
pub mod buffer_req {
    pub const DESTROY: u16 = 0;
}

/// Event opcodes for [`InterfaceId::Buffer`] (`0`).
pub mod buffer_evt {
    pub const RELEASED: u16 = 0;
}

/// Request opcodes for [`InterfaceId::Surface`] (`0..=1` in v1, `2..=3` in v2).
pub mod surface_req {
    pub const COMMIT: u16 = 0;
    pub const DESTROY: u16 = 1;
    pub const REQUEST_FRAME: u16 = 2;
    pub const REQUEST_FEEDBACK: u16 = 3;
}

/// Request opcodes for [`InterfaceId::AppView`] (`0` in v1, `1` in v2).
pub mod app_view_req {
    pub const DESTROY: u16 = 0;
    pub const ACK_CONFIGURE: u16 = 1;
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

/// Event opcodes for [`InterfaceId::Seat`] (`0` in v2).
pub mod seat_evt {
    pub const CAPABILITIES: u16 = 0;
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

/// Request opcodes for [`InterfaceId::Popup`] (`0..=1`).
pub mod popup_req {
    pub const REPOSITION: u16 = 0;
    pub const DESTROY: u16 = 1;
}

/// Event opcodes for [`InterfaceId::Popup`] (`0..=1`).
pub mod popup_evt {
    pub const CONFIGURE: u16 = 0;
    pub const DISMISSED: u16 = 1;
}

/// Request opcodes for [`InterfaceId::Clipboard`] (`0..=3`).
pub mod clipboard_req {
    pub const SET_SNAPSHOT: u16 = 0;
    pub const READ_SNAPSHOT: u16 = 1;
    pub const CLEAR: u16 = 2;
    pub const DESTROY: u16 = 3;
}

/// Event opcodes for [`InterfaceId::Clipboard`] (`0..=1`).
pub mod clipboard_evt {
    pub const OFFER_AVAILABLE: u16 = 0;
    pub const SNAPSHOT_DATA: u16 = 1;
}

/// Request opcodes for [`InterfaceId::Output`] (`0`).
pub mod output_req {
    pub const DESTROY: u16 = 0;
}

/// Event opcodes for [`InterfaceId::Output`] (`0..=3`).
pub mod output_evt {
    pub const GEOMETRY: u16 = 0;
    pub const MODE_CHANGED: u16 = 1;
    pub const REMOVED: u16 = 2;
    pub const DONE: u16 = 3;
}

/// Request opcodes for [`InterfaceId::FrameCredit`] (`0`).
pub mod frame_credit_req {
    pub const DESTROY: u16 = 0;
}

/// Event opcodes for [`InterfaceId::FrameCredit`] (`0`).
pub mod frame_credit_evt {
    pub const CREDIT: u16 = 0;
}

/// Request opcodes for [`InterfaceId::PresentationFeedback`] (`0`).
pub mod presentation_feedback_req {
    pub const DESTROY: u16 = 0;
}

/// Event opcodes for [`InterfaceId::PresentationFeedback`] (`0..=1`).
pub mod presentation_feedback_evt {
    pub const PRESENTED: u16 = 0;
    pub const DISCARDED: u16 = 1;
}

/// Client-to-server request payloads in v0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(
    clippy::large_enum_variant,
    reason = "inline fixed-capacity buffers keep Request Copy and zero-allocation"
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
    /// `Session.CreatePopup` (v2 Call, opcode 6).
    CreatePopup {
        queued_before: u64,
        new_id: ObjectId,
        version: u32,
        surface: ObjectId,
        parent: ObjectId,
        anchor_x: u32,
        anchor_y: u32,
        anchor_width: u32,
        anchor_height: u32,
        width: u32,
        height: u32,
    },
    /// `Session.CreateDialog` (v2 Call, opcode 7).
    CreateDialog {
        queued_before: u64,
        new_id: ObjectId,
        version: u32,
        surface: ObjectId,
        parent: u32,
        modal: bool,
    },
    /// `Buffer.Destroy` (Queued, opcode 0).
    BufferDestroy,
    /// `Surface.Commit` (v1 Queued, opcode 0).
    SurfaceCommit {
        seq: u64,
        buffer: ObjectId,
        damage: DamageRectList,
    },
    /// `Surface.Commit` (v2 Queued, opcode 0, trailing `trace: u64`).
    SurfaceCommitV2 {
        seq: u64,
        buffer: ObjectId,
        damage: DamageRectList,
        trace: u64,
    },
    /// `Surface.Destroy` (Queued, opcode 1).
    SurfaceDestroy,
    /// `Surface.RequestFrame` (v2 Call, opcode 2).
    SurfaceRequestFrame {
        queued_before: u64,
        new_id: ObjectId,
        version: u32,
    },
    /// `Surface.RequestFeedback` (v2 Call, opcode 3).
    SurfaceRequestFeedback {
        queued_before: u64,
        new_id: ObjectId,
        version: u32,
        commit_seq: u64,
    },
    /// `AppView.Destroy` (Queued, opcode 0).
    AppViewDestroy,
    /// `AppView.AckConfigure` (v2 Queued, opcode 1).
    AppViewAckConfigure { serial: u32 },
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
    /// `Popup.Reposition` (Call, opcode 0).
    PopupReposition {
        queued_before: u64,
        anchor_x: u32,
        anchor_y: u32,
        anchor_width: u32,
        anchor_height: u32,
        width: u32,
        height: u32,
    },
    /// `Popup.Destroy` (Queued, opcode 1).
    PopupDestroy,
    /// `Clipboard.SetSnapshot` (Call, opcode 0).
    ClipboardSetSnapshot {
        queued_before: u64,
        focus_surface: ObjectId,
        input_serial: u64,
        types: ClipboardTypeList,
        payload: ClipboardPayload,
    },
    /// `Clipboard.ReadSnapshot` (Call, opcode 1).
    ClipboardReadSnapshot {
        queued_before: u64,
        focus_surface: ObjectId,
        input_serial: u64,
        expected_version: u64,
        wanted_type: ClipboardTypeTag,
    },
    /// `Clipboard.Clear` (Call, opcode 2).
    ClipboardClear { queued_before: u64 },
    /// `Clipboard.Destroy` (Queued, opcode 3).
    ClipboardDestroy,
    /// `Output.Destroy` (Queued, opcode 0).
    OutputDestroy,
    /// `FrameCredit.Destroy` (Queued, opcode 0).
    FrameCreditDestroy,
    /// `PresentationFeedback.Destroy` (Queued, opcode 0).
    PresentationFeedbackDestroy,
    /// Privileged shell-extension request (`ShellManager` or `ShellSurface`).
    Shell(ShellRequest),
    /// Reserved core slot skeleton request (`7..=11`).
    Reserved(ReservedRequest),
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
            | Request::Pong { .. }
            | Request::CreatePopup { .. }
            | Request::CreateDialog { .. } => InterfaceId::Session,
            Request::BufferDestroy => InterfaceId::Buffer,
            Request::SurfaceCommit { .. }
            | Request::SurfaceCommitV2 { .. }
            | Request::SurfaceDestroy
            | Request::SurfaceRequestFrame { .. }
            | Request::SurfaceRequestFeedback { .. } => InterfaceId::Surface,
            Request::AppViewDestroy | Request::AppViewAckConfigure { .. } => InterfaceId::AppView,
            Request::SeatGetKeyboard { .. } | Request::SeatDestroy => InterfaceId::Seat,
            Request::KeyboardDestroy => InterfaceId::Keyboard,
            Request::PopupReposition { .. } | Request::PopupDestroy => InterfaceId::Popup,
            Request::ClipboardSetSnapshot { .. }
            | Request::ClipboardReadSnapshot { .. }
            | Request::ClipboardClear { .. }
            | Request::ClipboardDestroy => InterfaceId::Clipboard,
            Request::OutputDestroy => InterfaceId::Output,
            Request::FrameCreditDestroy => InterfaceId::FrameCredit,
            Request::PresentationFeedbackDestroy => InterfaceId::PresentationFeedback,
            Request::Shell(req) => req.interface(),
            Request::Reserved(req) => req.interface(),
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
            Request::CreatePopup { .. } => session_req::CREATE_POPUP,
            Request::CreateDialog { .. } => session_req::CREATE_DIALOG,
            Request::BufferDestroy => buffer_req::DESTROY,
            Request::SurfaceCommit { .. } | Request::SurfaceCommitV2 { .. } => surface_req::COMMIT,
            Request::SurfaceDestroy => surface_req::DESTROY,
            Request::SurfaceRequestFrame { .. } => surface_req::REQUEST_FRAME,
            Request::SurfaceRequestFeedback { .. } => surface_req::REQUEST_FEEDBACK,
            Request::AppViewDestroy => app_view_req::DESTROY,
            Request::AppViewAckConfigure { .. } => app_view_req::ACK_CONFIGURE,
            Request::SeatGetKeyboard { .. } => seat_req::GET_KEYBOARD,
            Request::SeatDestroy => seat_req::DESTROY,
            Request::KeyboardDestroy => keyboard_req::DESTROY,
            Request::PopupReposition { .. } => popup_req::REPOSITION,
            Request::PopupDestroy => popup_req::DESTROY,
            Request::ClipboardSetSnapshot { .. } => clipboard_req::SET_SNAPSHOT,
            Request::ClipboardReadSnapshot { .. } => clipboard_req::READ_SNAPSHOT,
            Request::ClipboardClear { .. } => clipboard_req::CLEAR,
            Request::ClipboardDestroy => clipboard_req::DESTROY,
            Request::OutputDestroy => output_req::DESTROY,
            Request::FrameCreditDestroy => frame_credit_req::DESTROY,
            Request::PresentationFeedbackDestroy => presentation_feedback_req::DESTROY,
            Request::Shell(req) => req.opcode(),
            Request::Reserved(req) => req.opcode(),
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
            | Request::CreatePopup { .. }
            | Request::CreateDialog { .. }
            | Request::SurfaceRequestFrame { .. }
            | Request::SurfaceRequestFeedback { .. }
            | Request::SeatGetKeyboard { .. }
            | Request::PopupReposition { .. }
            | Request::ClipboardSetSnapshot { .. }
            | Request::ClipboardReadSnapshot { .. }
            | Request::ClipboardClear { .. } => DeliveryPath::Call,
            Request::Pong { .. }
            | Request::BufferDestroy
            | Request::SurfaceCommit { .. }
            | Request::SurfaceCommitV2 { .. }
            | Request::SurfaceDestroy
            | Request::AppViewDestroy
            | Request::AppViewAckConfigure { .. }
            | Request::SeatDestroy
            | Request::KeyboardDestroy
            | Request::PopupDestroy
            | Request::ClipboardDestroy
            | Request::OutputDestroy
            | Request::FrameCreditDestroy
            | Request::PresentationFeedbackDestroy => DeliveryPath::Queued,
            Request::Shell(req) => req.path(),
            Request::Reserved(req) => req.path(),
        }
    }

    /// Minimum target object version required for this request.
    pub const fn min_version(&self) -> u32 {
        match self {
            Request::CreatePopup { .. }
            | Request::CreateDialog { .. }
            | Request::SurfaceCommitV2 { .. }
            | Request::SurfaceRequestFrame { .. }
            | Request::SurfaceRequestFeedback { .. }
            | Request::AppViewAckConfigure { .. } => 2,
            Request::Shell(req) => req.min_version(),
            Request::Hello { .. }
            | Request::Bind { .. }
            | Request::CreateBuffer { .. }
            | Request::CreateSurface { .. }
            | Request::CreateAppView { .. }
            | Request::Pong { .. }
            | Request::BufferDestroy
            | Request::SurfaceCommit { .. }
            | Request::SurfaceDestroy
            | Request::AppViewDestroy
            | Request::SeatGetKeyboard { .. }
            | Request::SeatDestroy
            | Request::KeyboardDestroy
            | Request::PopupReposition { .. }
            | Request::PopupDestroy
            | Request::ClipboardSetSnapshot { .. }
            | Request::ClipboardReadSnapshot { .. }
            | Request::ClipboardClear { .. }
            | Request::ClipboardDestroy
            | Request::OutputDestroy
            | Request::FrameCreditDestroy
            | Request::PresentationFeedbackDestroy
            | Request::Reserved(_) => 1,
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

/// Server-to-client event payloads in v0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(
    clippy::large_enum_variant,
    reason = "inline fixed-capacity buffers keep Event Copy and zero-allocation"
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
    /// `Session.Lost` (v2 Reserved event, opcode 4, non-zero `epoch`).
    SessionLost { epoch: Epoch },
    /// `Buffer.Released` (Reserved event, opcode 0).
    BufferReleased { commit_seq: u64 },
    /// `AppView.Configure` (v1 Ordinary event, opcode 0).
    AppViewConfigure { width: u32, height: u32 },
    /// `AppView.Configure` (v2 Ordinary event, opcode 0, with `serial`).
    AppViewConfigureV2 {
        width: u32,
        height: u32,
        serial: u32,
    },
    /// `Seat.Capabilities` (v2 Ordinary event, opcode 0).
    SeatCapabilities { caps: SeatCapabilities },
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
    /// `Keyboard.Key` (v1 Ordinary event, opcode 2).
    KeyboardKey {
        surface: ObjectId,
        epoch: Epoch,
        focus_gen: FocusGen,
        event: KeyEvent,
    },
    /// `Keyboard.Key` (v2 Ordinary event, opcode 2, trailing `trace: u64` and `NamedKey 1..=13`).
    KeyboardKeyV2 {
        surface: ObjectId,
        epoch: Epoch,
        focus_gen: FocusGen,
        event: KeyEvent,
        trace: u64,
    },
    /// `Keyboard.Overflow` (Reserved event, opcode 3).
    KeyboardOverflow,
    /// `Popup.Configure` (Ordinary event, opcode 0).
    PopupConfigure {
        x: u32,
        y: u32,
        width: u32,
        height: u32,
    },
    /// `Popup.Dismissed` (Ordinary event, opcode 1).
    PopupDismissed,
    /// `Clipboard.OfferAvailable` (Ordinary event, opcode 0).
    ClipboardOfferAvailable {
        version: u64,
        types: ClipboardTypeList,
    },
    /// `Clipboard.SnapshotData` (Reserved event delivered before `ReadSnapshot` `Reply::Ok`, opcode 1).
    ClipboardSnapshotData {
        version: u64,
        type_tag: ClipboardTypeTag,
        payload: ClipboardPayload,
    },
    /// `Output.Geometry` (Ordinary event, opcode 0).
    OutputGeometry {
        output_id: u32,
        x: u32,
        y: u32,
        logical_width: u32,
        logical_height: u32,
        transform: OutputTransform,
        scale_num: u32,
        scale_den: u32,
    },
    /// `Output.ModeChanged` (Ordinary event, opcode 1).
    OutputModeChanged {
        output_id: u32,
        logical_width: u32,
        logical_height: u32,
        refresh_millihz: u32,
    },
    /// `Output.Removed` (Ordinary event, opcode 2).
    OutputRemoved { output_id: u32 },
    /// `Output.Done` (Ordinary event, opcode 3).
    OutputDone { output_id: u32 },
    /// `FrameCredit.Credit` (Ordinary event, opcode 0).
    FrameCredit { target_time: u64, interval_ns: u64 },
    /// `PresentationFeedback.Presented` (Ordinary event, opcode 0).
    PresentationPresented {
        commit_seq: u64,
        time: u64,
        trace: u64,
    },
    /// `PresentationFeedback.Discarded` (Ordinary event, opcode 1).
    PresentationDiscarded { commit_seq: u64, trace: u64 },
    /// Privileged shell-extension event (`ShellManager` or `ShellSurface`).
    Shell(ShellEvent),
    /// Reserved core slot skeleton event (`7..=11`).
    Reserved(ReservedEvent),
}

impl Event {
    /// Source interface of this event.
    pub const fn interface(&self) -> InterfaceId {
        match self {
            Event::Welcome { .. }
            | Event::Reply { .. }
            | Event::Ping { .. }
            | Event::Violation { .. }
            | Event::SessionLost { .. } => InterfaceId::Session,
            Event::BufferReleased { .. } => InterfaceId::Buffer,
            Event::AppViewConfigure { .. } | Event::AppViewConfigureV2 { .. } => {
                InterfaceId::AppView
            }
            Event::SeatCapabilities { .. } => InterfaceId::Seat,
            Event::KeyboardEnter { .. }
            | Event::KeyboardLeave { .. }
            | Event::KeyboardKey { .. }
            | Event::KeyboardKeyV2 { .. }
            | Event::KeyboardOverflow => InterfaceId::Keyboard,
            Event::PopupConfigure { .. } | Event::PopupDismissed => InterfaceId::Popup,
            Event::ClipboardOfferAvailable { .. } | Event::ClipboardSnapshotData { .. } => {
                InterfaceId::Clipboard
            }
            Event::OutputGeometry { .. }
            | Event::OutputModeChanged { .. }
            | Event::OutputRemoved { .. }
            | Event::OutputDone { .. } => InterfaceId::Output,
            Event::FrameCredit { .. } => InterfaceId::FrameCredit,
            Event::PresentationPresented { .. } | Event::PresentationDiscarded { .. } => {
                InterfaceId::PresentationFeedback
            }
            Event::Shell(evt) => evt.interface(),
            Event::Reserved(evt) => evt.interface(),
        }
    }

    /// Event opcode within [`Self::interface`].
    pub const fn opcode(&self) -> u16 {
        match self {
            Event::Welcome { .. } => session_evt::WELCOME,
            Event::Reply { .. } => session_evt::REPLY,
            Event::Ping { .. } => session_evt::PING,
            Event::Violation { .. } => session_evt::VIOLATION,
            Event::SessionLost { .. } => session_evt::LOST,
            Event::BufferReleased { .. } => buffer_evt::RELEASED,
            Event::AppViewConfigure { .. } | Event::AppViewConfigureV2 { .. } => {
                app_view_evt::CONFIGURE
            }
            Event::SeatCapabilities { .. } => seat_evt::CAPABILITIES,
            Event::KeyboardEnter { .. } => keyboard_evt::ENTER,
            Event::KeyboardLeave { .. } => keyboard_evt::LEAVE,
            Event::KeyboardKey { .. } | Event::KeyboardKeyV2 { .. } => keyboard_evt::KEY,
            Event::KeyboardOverflow => keyboard_evt::OVERFLOW,
            Event::PopupConfigure { .. } => popup_evt::CONFIGURE,
            Event::PopupDismissed => popup_evt::DISMISSED,
            Event::ClipboardOfferAvailable { .. } => clipboard_evt::OFFER_AVAILABLE,
            Event::ClipboardSnapshotData { .. } => clipboard_evt::SNAPSHOT_DATA,
            Event::OutputGeometry { .. } => output_evt::GEOMETRY,
            Event::OutputModeChanged { .. } => output_evt::MODE_CHANGED,
            Event::OutputRemoved { .. } => output_evt::REMOVED,
            Event::OutputDone { .. } => output_evt::DONE,
            Event::FrameCredit { .. } => frame_credit_evt::CREDIT,
            Event::PresentationPresented { .. } => presentation_feedback_evt::PRESENTED,
            Event::PresentationDiscarded { .. } => presentation_feedback_evt::DISCARDED,
            Event::Shell(evt) => evt.opcode(),
            Event::Reserved(evt) => evt.opcode(),
        }
    }

    /// Delivery path (`Reply`, `Event`, or `EventReserved`).
    pub const fn path(&self) -> DeliveryPath {
        match self {
            Event::Welcome { .. } | Event::Reply { .. } => DeliveryPath::Reply,
            Event::Violation { .. }
            | Event::SessionLost { .. }
            | Event::BufferReleased { .. }
            | Event::KeyboardOverflow
            | Event::ClipboardSnapshotData { .. } => DeliveryPath::EventReserved,
            Event::Shell(evt) => evt.path(),
            Event::Reserved(evt) => evt.path(),
            Event::Ping { .. }
            | Event::AppViewConfigure { .. }
            | Event::AppViewConfigureV2 { .. }
            | Event::SeatCapabilities { .. }
            | Event::KeyboardEnter { .. }
            | Event::KeyboardLeave { .. }
            | Event::KeyboardKey { .. }
            | Event::KeyboardKeyV2 { .. }
            | Event::PopupConfigure { .. }
            | Event::PopupDismissed
            | Event::ClipboardOfferAvailable { .. }
            | Event::OutputGeometry { .. }
            | Event::OutputModeChanged { .. }
            | Event::OutputRemoved { .. }
            | Event::OutputDone { .. }
            | Event::FrameCredit { .. }
            | Event::PresentationPresented { .. }
            | Event::PresentationDiscarded { .. } => DeliveryPath::Event,
        }
    }
}

/// Unified protocol message across all core, shell-extension, and reserved interfaces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(
    clippy::large_enum_variant,
    reason = "inline fixed-capacity buffers keep Message Copy and zero-allocation"
)]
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

const _: () = assert!(core::mem::size_of::<Request>() <= 5_120);
const _: () = assert!(core::mem::size_of::<Event>() <= 4_352);

/// Highest valid `NamedKey` number for a `Keyboard` object at `version`.
pub const fn max_named_key_for_version(version: u32) -> u16 {
    if version >= 2 {
        MAX_KEYBOARD_V2_NAMED_KEY
    } else {
        MAX_KEYBOARD_V1_NAMED_KEY
    }
}

/// Degrades a [`KeyEvent`] for delivery to a `Keyboard` peer pinned at `version`.
///
/// On `Keyboard` version `1`, named keys above [`MAX_KEYBOARD_V1_NAMED_KEY`]
/// (`10..=13`: `UP`, `DOWN`, `PAGE_UP`, `PAGE_DOWN`) degrade to
/// `KeyMeaning::Char('\0')` (`U+0000`, a non-printable control scalar) while
/// preserving the physical [`HidUsage`], modifiers, action, timestamp, and
/// synthetic flag. On `Keyboard` version `>= 2`, the event is returned unchanged.
pub const fn degrade_key_event_for_version(mut event: KeyEvent, version: u32) -> KeyEvent {
    if version <= 1
        && let KeyMeaning::Named(named) = event.meaning
        && named.number() > MAX_KEYBOARD_V1_NAMED_KEY
    {
        event.meaning = KeyMeaning::Char('\0');
    }
    event
}

/// Validates a `KeyEvent` against `Keyboard` version rules before wire encoding or after decoding.
pub(crate) fn validate_key_event(event: &KeyEvent, version: u32) -> Result<(), ViolationReason> {
    if event.synthetic && event.action != KeyAction::Release {
        return Err(ViolationReason::OutOfRange);
    }
    if event.mods.bits() & MOD_RESERVED_MASK != 0 {
        return Err(ViolationReason::OutOfRange);
    }
    if let KeyMeaning::Named(named) = event.meaning {
        let num = named.number();
        let max_named = max_named_key_for_version(version);
        if num == 0 || num > max_named {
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
            let max_named = max_named_key_for_version(version);
            if num == 0 || num > max_named {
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
