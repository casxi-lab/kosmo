//! Privileged shell-extension interfaces (`ShellManager` `0x0100`, `ShellSurface` `0x0101`)
//! and their 11 canonical wire messages (6 client requests and 5 must-deliver server events).
//!
//! These extension interfaces sit in the privileged `0x0100..=0x01FF` range and
//! are kept separate from the 6 core protocol v0 interfaces (`1..=6`) and 23
//! core messages.

use crate::error::{EncodeError, ViolationReason};
use crate::types::{DeliveryPath, InterfaceId, ObjectId, OutputTransform};
use crate::wire::{WireReader, WireWriter};

/// Baseline v1 version of [`InterfaceId::ShellManager`] (`0x0100`).
pub const SHELL_MANAGER_VERSION: u32 = 1;

/// Baseline v1 version of [`InterfaceId::ShellSurface`] (`0x0101`).
pub const SHELL_SURFACE_VERSION: u32 = 1;

/// Extended v2 version of [`InterfaceId::ShellManager`] (`0x0100`).
pub const SHELL_MANAGER_V2_VERSION: u32 = 2;

/// Extended v2 version of [`InterfaceId::ShellSurface`] (`0x0101`).
pub const SHELL_SURFACE_V2_VERSION: u32 = 2;

/// Number of defined privileged shell-extension object interfaces.
pub const SHELL_EXTENSION_OBJECT_COUNT: usize = 2;

/// Number of v1 privileged shell-extension wire messages (6 requests + 5 events).
pub const SHELL_EXTENSION_MESSAGE_COUNT: usize = 11;

/// Number of v2 privileged shell-extension distinct opcodes (11 requests + 9 events).
pub const SHELL_EXTENSION_V2_MESSAGE_COUNT: usize = 20;

/// Role assigned to a privileged [`InterfaceId::ShellSurface`] at creation time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum ShellSurfaceRole {
    /// Persistent status bar chrome.
    StatusBar = 1,
    /// Desktop background surface.
    Background = 2,
    /// Transient shell overlay surface.
    Overlay = 3,
}

impl ShellSurfaceRole {
    /// Encodes the role as its canonical `u8` wire code.
    pub const fn to_wire(self) -> u8 {
        self as u8
    }

    /// Decodes a `u8` wire code, rejecting unknown values with [`ViolationReason::OutOfRange`].
    pub const fn from_wire(code: u8) -> Result<Self, ViolationReason> {
        match code {
            1 => Ok(Self::StatusBar),
            2 => Ok(Self::Background),
            3 => Ok(Self::Overlay),
            _ => Err(ViolationReason::OutOfRange),
        }
    }
}

/// Stacking layer requested by `ShellSurface.SetPlacement` or `ShellSurface.SetLayer`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum ShellLayer {
    /// Bottom background layer (permitted on `ShellSurface` v2+; rejected on v1).
    Background = 0,
    /// Application window layer (rejected for shell surfaces on v1 and v2).
    Application = 1,
    /// Shell chrome layer (permitted on `ShellSurface` v1 and v2).
    Shell = 2,
    /// Overlay layer above shell chrome (permitted on `ShellSurface` v2+; rejected on v1).
    Overlay = 3,
    /// Server-reserved trusted layer (never permitted for client sessions).
    Trusted = 4,
}

impl ShellLayer {
    /// Encodes the layer as its canonical `u8` wire code.
    pub const fn to_wire(self) -> u8 {
        self as u8
    }

    /// Decodes a `u8` wire code, rejecting unknown values with [`ViolationReason::OutOfRange`].
    pub const fn from_wire(code: u8) -> Result<Self, ViolationReason> {
        match code {
            0 => Ok(Self::Background),
            1 => Ok(Self::Application),
            2 => Ok(Self::Shell),
            3 => Ok(Self::Overlay),
            4 => Ok(Self::Trusted),
            _ => Err(ViolationReason::OutOfRange),
        }
    }
}

/// View role reported in `ShellManager.ViewAppeared`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum ShellViewRole {
    /// Standard application view.
    Application = 1,
    /// Privileged shell surface view.
    Shell = 2,
}

impl ShellViewRole {
    /// Encodes the view role as its canonical `u8` wire code.
    pub const fn to_wire(self) -> u8 {
        self as u8
    }

    /// Decodes a `u8` wire code, rejecting unknown values with [`ViolationReason::OutOfRange`].
    pub const fn from_wire(code: u8) -> Result<Self, ViolationReason> {
        match code {
            1 => Ok(Self::Application),
            2 => Ok(Self::Shell),
            _ => Err(ViolationReason::OutOfRange),
        }
    }
}

/// Job scope requested in `ShellManager.RequestStop`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum ShellStopScope {
    /// Stop all running jobs belonging to the targeted session.
    FocusedJobs = 1,
}

impl ShellStopScope {
    /// Encodes the stop scope as its canonical `u8` wire code.
    pub const fn to_wire(self) -> u8 {
        self as u8
    }

    /// Decodes a `u8` wire code, rejecting unknown values with [`ViolationReason::OutOfRange`].
    pub const fn from_wire(code: u8) -> Result<Self, ViolationReason> {
        match code {
            1 => Ok(Self::FocusedJobs),
            _ => Err(ViolationReason::OutOfRange),
        }
    }
}

/// Outcome reported asynchronously in `ShellManager.StopReported`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum ShellStopOutcome {
    /// Stop request was accepted for delivery.
    Accepted = 0,
    /// Target peer was unknown to the stop supervisor.
    RejectedUnknownPeer = 1,
    /// Stop request was denied by policy.
    RejectedDenied = 2,
    /// Stop delivery failed.
    RejectedFailed = 3,
    /// Reserved stop-control queue was full.
    QueueFull = 4,
}

impl ShellStopOutcome {
    /// Encodes the outcome as its canonical `u8` wire code.
    pub const fn to_wire(self) -> u8 {
        self as u8
    }

    /// Decodes a `u8` wire code, rejecting unknown values with [`ViolationReason::OutOfRange`].
    pub const fn from_wire(code: u8) -> Result<Self, ViolationReason> {
        match code {
            0 => Ok(Self::Accepted),
            1 => Ok(Self::RejectedUnknownPeer),
            2 => Ok(Self::RejectedDenied),
            3 => Ok(Self::RejectedFailed),
            4 => Ok(Self::QueueFull),
            _ => Err(ViolationReason::OutOfRange),
        }
    }
}

/// Request opcodes for [`InterfaceId::ShellManager`] (`0..=3` in v1, `4..=6` in v2).
pub mod shell_manager_req {
    pub const CREATE_SHELL_SURFACE: u16 = 0;
    pub const ACTIVATE_VIEW: u16 = 1;
    pub const REQUEST_STOP: u16 = 2;
    pub const DESTROY: u16 = 3;
    pub const FOCUS_VIEW: u16 = 4;
    pub const ADD_LOGICAL_OUTPUT: u16 = 5;
    pub const REMOVE_LOGICAL_OUTPUT: u16 = 6;
}

/// Event opcodes for [`InterfaceId::ShellManager`] (`0..=3` in v1, `4..=7` in v2).
pub mod shell_manager_evt {
    pub const VIEW_APPEARED: u16 = 0;
    pub const VIEW_DISAPPEARED: u16 = 1;
    pub const ACTIVE_VIEW_CHANGED: u16 = 2;
    pub const STOP_REPORTED: u16 = 3;
    pub const VIEW_READY: u16 = 4;
    pub const VIEW_UNRESPONSIVE: u16 = 5;
    pub const VIEW_RECOVERED: u16 = 6;
    pub const APP_DIALOG_REQUESTED: u16 = 7;
}

/// Request opcodes for [`InterfaceId::ShellSurface`] (`0..=1` in v1, `2..=3` in v2).
pub mod shell_surface_req {
    pub const SET_PLACEMENT: u16 = 0;
    pub const DESTROY: u16 = 1;
    pub const SET_VISIBLE: u16 = 2;
    pub const SET_LAYER: u16 = 3;
}

/// Event opcodes for [`InterfaceId::ShellSurface`] (`0`).
pub mod shell_surface_evt {
    pub const CONFIGURE: u16 = 0;
}

/// Privileged shell-extension client-to-server requests (6 v1 + 6 v2 forms).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellRequest {
    /// `ShellManager.CreateShellSurface` (Call, opcode 0, 32-byte frame).
    CreateShellSurface {
        queued_before: u64,
        new_id: ObjectId,
        version: u32,
        surface: ObjectId,
        role: ShellSurfaceRole,
    },
    /// `ShellManager.ActivateView` (Call, opcode 1, 24-byte frame).
    ActivateView { queued_before: u64, view_id: u64 },
    /// `ShellManager.RequestStop` (Call, opcode 2, 28-byte frame; `session_id == 0` targets foreground).
    RequestStop {
        queued_before: u64,
        session_id: u64,
        scope: ShellStopScope,
    },
    /// `ShellManager.Destroy` (Queued, opcode 3, 8-byte frame).
    DestroyManager,
    /// `ShellManager.FocusView` (v2 Call, opcode 4, 24-byte frame; `view_id != 0`).
    FocusView { queued_before: u64, view_id: u64 },
    /// `ShellManager.AddLogicalOutput` (v2 Call, opcode 5, 44-byte frame).
    AddLogicalOutput {
        queued_before: u64,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
        transform: OutputTransform,
        scale_num: u32,
        scale_den: u32,
    },
    /// `ShellManager.RemoveLogicalOutput` (v2 Call, opcode 6, 20-byte frame; `output_id != 0`).
    RemoveLogicalOutput { queued_before: u64, output_id: u32 },
    /// `ShellSurface.SetPlacement` (v1 Call, opcode 0, 36-byte frame).
    SetPlacement {
        queued_before: u64,
        layer: ShellLayer,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
    },
    /// `ShellSurface.SetPlacement` (v2 Call, opcode 0, 40-byte frame with `output_id`).
    SetPlacementV2 {
        queued_before: u64,
        layer: ShellLayer,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
        output_id: u32,
    },
    /// `ShellSurface.Destroy` (Queued, opcode 1, 8-byte frame).
    DestroySurface,
    /// `ShellSurface.SetVisible` (v2 Call, opcode 2, 20-byte frame).
    SetVisible { queued_before: u64, visible: bool },
    /// `ShellSurface.SetLayer` (v2 Call, opcode 3, 20-byte frame).
    SetLayer {
        queued_before: u64,
        layer: ShellLayer,
    },
}

impl ShellRequest {
    /// Target shell-extension interface for this request.
    pub const fn interface(&self) -> InterfaceId {
        match self {
            ShellRequest::CreateShellSurface { .. }
            | ShellRequest::ActivateView { .. }
            | ShellRequest::RequestStop { .. }
            | ShellRequest::DestroyManager
            | ShellRequest::FocusView { .. }
            | ShellRequest::AddLogicalOutput { .. }
            | ShellRequest::RemoveLogicalOutput { .. } => InterfaceId::ShellManager,
            ShellRequest::SetPlacement { .. }
            | ShellRequest::SetPlacementV2 { .. }
            | ShellRequest::DestroySurface
            | ShellRequest::SetVisible { .. }
            | ShellRequest::SetLayer { .. } => InterfaceId::ShellSurface,
        }
    }

    /// Opcode within [`Self::interface`].
    pub const fn opcode(&self) -> u16 {
        match self {
            ShellRequest::CreateShellSurface { .. } => shell_manager_req::CREATE_SHELL_SURFACE,
            ShellRequest::ActivateView { .. } => shell_manager_req::ACTIVATE_VIEW,
            ShellRequest::RequestStop { .. } => shell_manager_req::REQUEST_STOP,
            ShellRequest::DestroyManager => shell_manager_req::DESTROY,
            ShellRequest::FocusView { .. } => shell_manager_req::FOCUS_VIEW,
            ShellRequest::AddLogicalOutput { .. } => shell_manager_req::ADD_LOGICAL_OUTPUT,
            ShellRequest::RemoveLogicalOutput { .. } => shell_manager_req::REMOVE_LOGICAL_OUTPUT,
            ShellRequest::SetPlacement { .. } | ShellRequest::SetPlacementV2 { .. } => {
                shell_surface_req::SET_PLACEMENT
            }
            ShellRequest::DestroySurface => shell_surface_req::DESTROY,
            ShellRequest::SetVisible { .. } => shell_surface_req::SET_VISIBLE,
            ShellRequest::SetLayer { .. } => shell_surface_req::SET_LAYER,
        }
    }

    /// Delivery path (`Call` or `Queued`).
    pub const fn path(&self) -> DeliveryPath {
        match self {
            ShellRequest::DestroyManager | ShellRequest::DestroySurface => DeliveryPath::Queued,
            ShellRequest::CreateShellSurface { .. }
            | ShellRequest::ActivateView { .. }
            | ShellRequest::RequestStop { .. }
            | ShellRequest::FocusView { .. }
            | ShellRequest::AddLogicalOutput { .. }
            | ShellRequest::RemoveLogicalOutput { .. }
            | ShellRequest::SetPlacement { .. }
            | ShellRequest::SetPlacementV2 { .. }
            | ShellRequest::SetVisible { .. }
            | ShellRequest::SetLayer { .. } => DeliveryPath::Call,
        }
    }

    /// Minimum target object version required for this request.
    pub const fn min_version(&self) -> u32 {
        match self {
            ShellRequest::FocusView { .. }
            | ShellRequest::AddLogicalOutput { .. }
            | ShellRequest::RemoveLogicalOutput { .. }
            | ShellRequest::SetPlacementV2 { .. }
            | ShellRequest::SetVisible { .. }
            | ShellRequest::SetLayer { .. } => 2,
            ShellRequest::CreateShellSurface { .. }
            | ShellRequest::ActivateView { .. }
            | ShellRequest::RequestStop { .. }
            | ShellRequest::DestroyManager
            | ShellRequest::SetPlacement { .. }
            | ShellRequest::DestroySurface => 1,
        }
    }
}

/// Privileged shell-extension must-deliver server-to-client events (5 v1 + 4 v2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellEvent {
    /// `ShellManager.ViewAppeared` (Reserved event, opcode 0, 28-byte frame).
    ViewAppeared {
        view_id: u64,
        session_id: u64,
        role: ShellViewRole,
    },
    /// `ShellManager.ViewDisappeared` (Reserved event, opcode 1, 24-byte frame).
    ViewDisappeared { view_id: u64, session_id: u64 },
    /// `ShellManager.ActiveViewChanged` (Reserved event, opcode 2, 32-byte frame).
    ActiveViewChanged {
        view_id: u64,
        session_id: u64,
        focus_gen: u64,
    },
    /// `ShellManager.StopReported` (Reserved event, opcode 3, 20-byte frame).
    StopReported {
        stop_id: u64,
        outcome: ShellStopOutcome,
    },
    /// `ShellManager.ViewReady` (v2 Reserved event, opcode 4, 24-byte frame).
    ViewReady { view_id: u64, session_id: u64 },
    /// `ShellManager.ViewUnresponsive` (v2 Reserved event, opcode 5, 24-byte frame).
    ViewUnresponsive { view_id: u64, session_id: u64 },
    /// `ShellManager.ViewRecovered` (v2 Reserved event, opcode 6, 24-byte frame).
    ViewRecovered { view_id: u64, session_id: u64 },
    /// `ShellManager.AppDialogRequested` (v2 Reserved event, opcode 7, 36-byte frame).
    AppDialogRequested {
        view_id: u64,
        session_id: u64,
        parent_view_id: u64,
        modal: bool,
    },
    /// `ShellSurface.Configure` (Reserved event, opcode 0, 16-byte frame).
    Configure { width: u32, height: u32 },
}

impl ShellEvent {
    /// Source shell-extension interface for this event.
    pub const fn interface(&self) -> InterfaceId {
        match self {
            ShellEvent::Configure { .. } => InterfaceId::ShellSurface,
            ShellEvent::ViewAppeared { .. }
            | ShellEvent::ViewDisappeared { .. }
            | ShellEvent::ActiveViewChanged { .. }
            | ShellEvent::StopReported { .. }
            | ShellEvent::ViewReady { .. }
            | ShellEvent::ViewUnresponsive { .. }
            | ShellEvent::ViewRecovered { .. }
            | ShellEvent::AppDialogRequested { .. } => InterfaceId::ShellManager,
        }
    }

    /// Opcode within [`Self::interface`].
    pub const fn opcode(&self) -> u16 {
        match self {
            ShellEvent::ViewAppeared { .. } => shell_manager_evt::VIEW_APPEARED,
            ShellEvent::ViewDisappeared { .. } => shell_manager_evt::VIEW_DISAPPEARED,
            ShellEvent::ActiveViewChanged { .. } => shell_manager_evt::ACTIVE_VIEW_CHANGED,
            ShellEvent::StopReported { .. } => shell_manager_evt::STOP_REPORTED,
            ShellEvent::ViewReady { .. } => shell_manager_evt::VIEW_READY,
            ShellEvent::ViewUnresponsive { .. } => shell_manager_evt::VIEW_UNRESPONSIVE,
            ShellEvent::ViewRecovered { .. } => shell_manager_evt::VIEW_RECOVERED,
            ShellEvent::AppDialogRequested { .. } => shell_manager_evt::APP_DIALOG_REQUESTED,
            ShellEvent::Configure { .. } => shell_surface_evt::CONFIGURE,
        }
    }

    /// Delivery path (all shell-extension events use [`DeliveryPath::EventReserved`]).
    pub const fn path(&self) -> DeliveryPath {
        DeliveryPath::EventReserved
    }
}

pub(crate) fn encode_shell_request_body(
    request: &ShellRequest,
    writer: &mut WireWriter<'_>,
) -> Result<(), EncodeError> {
    match *request {
        ShellRequest::CreateShellSurface {
            queued_before,
            new_id,
            version,
            surface,
            role,
        } => {
            if version == 0 {
                return Err(EncodeError::InvalidField(ViolationReason::OutOfRange));
            }
            writer.write_u64(queued_before)?;
            writer.write_u32(new_id.get())?;
            writer.write_u32(version)?;
            writer.write_u32(surface.get())?;
            writer.write_u8(role.to_wire())?;
        }
        ShellRequest::ActivateView {
            queued_before,
            view_id,
        }
        | ShellRequest::FocusView {
            queued_before,
            view_id,
        } => {
            if view_id == 0 {
                return Err(EncodeError::InvalidField(ViolationReason::OutOfRange));
            }
            writer.write_u64(queued_before)?;
            writer.write_u64(view_id)?;
        }
        ShellRequest::RequestStop {
            queued_before,
            session_id,
            scope,
        } => {
            writer.write_u64(queued_before)?;
            writer.write_u64(session_id)?;
            writer.write_u8(scope.to_wire())?;
        }
        ShellRequest::DestroyManager | ShellRequest::DestroySurface => {}
        ShellRequest::AddLogicalOutput {
            queued_before,
            x,
            y,
            width,
            height,
            transform,
            scale_num,
            scale_den,
        } => {
            if scale_num == 0 || scale_den == 0 {
                return Err(EncodeError::InvalidField(ViolationReason::OutOfRange));
            }
            writer.write_u64(queued_before)?;
            writer.write_u32(x)?;
            writer.write_u32(y)?;
            writer.write_u32(width)?;
            writer.write_u32(height)?;
            writer.write_u8(transform.to_wire())?;
            writer.write_u32(scale_num)?;
            writer.write_u32(scale_den)?;
        }
        ShellRequest::RemoveLogicalOutput {
            queued_before,
            output_id,
        } => {
            if output_id == 0 {
                return Err(EncodeError::InvalidField(ViolationReason::OutOfRange));
            }
            writer.write_u64(queued_before)?;
            writer.write_u32(output_id)?;
        }
        ShellRequest::SetPlacement {
            queued_before,
            layer,
            x,
            y,
            width,
            height,
        } => {
            writer.write_u64(queued_before)?;
            writer.write_u8(layer.to_wire())?;
            writer.write_u32(x)?;
            writer.write_u32(y)?;
            writer.write_u32(width)?;
            writer.write_u32(height)?;
        }
        ShellRequest::SetPlacementV2 {
            queued_before,
            layer,
            x,
            y,
            width,
            height,
            output_id,
        } => {
            writer.write_u64(queued_before)?;
            writer.write_u8(layer.to_wire())?;
            writer.write_u32(x)?;
            writer.write_u32(y)?;
            writer.write_u32(width)?;
            writer.write_u32(height)?;
            writer.write_u32(output_id)?;
        }
        ShellRequest::SetVisible {
            queued_before,
            visible,
        } => {
            writer.write_u64(queued_before)?;
            writer.write_bool(visible)?;
        }
        ShellRequest::SetLayer {
            queued_before,
            layer,
        } => {
            writer.write_u64(queued_before)?;
            writer.write_u8(layer.to_wire())?;
        }
    }
    Ok(())
}

pub(crate) fn encode_shell_event_body(
    event: &ShellEvent,
    writer: &mut WireWriter<'_>,
) -> Result<(), EncodeError> {
    match *event {
        ShellEvent::ViewAppeared {
            view_id,
            session_id,
            role,
        } => {
            if view_id == 0 || session_id == 0 {
                return Err(EncodeError::InvalidField(ViolationReason::OutOfRange));
            }
            writer.write_u64(view_id)?;
            writer.write_u64(session_id)?;
            writer.write_u8(role.to_wire())?;
        }
        ShellEvent::ViewDisappeared {
            view_id,
            session_id,
        }
        | ShellEvent::ViewReady {
            view_id,
            session_id,
        }
        | ShellEvent::ViewUnresponsive {
            view_id,
            session_id,
        }
        | ShellEvent::ViewRecovered {
            view_id,
            session_id,
        } => {
            if view_id == 0 || session_id == 0 {
                return Err(EncodeError::InvalidField(ViolationReason::OutOfRange));
            }
            writer.write_u64(view_id)?;
            writer.write_u64(session_id)?;
        }
        ShellEvent::AppDialogRequested {
            view_id,
            session_id,
            parent_view_id,
            modal,
        } => {
            if view_id == 0 || session_id == 0 {
                return Err(EncodeError::InvalidField(ViolationReason::OutOfRange));
            }
            writer.write_u64(view_id)?;
            writer.write_u64(session_id)?;
            writer.write_u64(parent_view_id)?;
            writer.write_bool(modal)?;
        }
        ShellEvent::ActiveViewChanged {
            view_id,
            session_id,
            focus_gen,
        } => {
            if (view_id == 0) != (session_id == 0) {
                return Err(EncodeError::InvalidField(ViolationReason::OutOfRange));
            }
            writer.write_u64(view_id)?;
            writer.write_u64(session_id)?;
            writer.write_u64(focus_gen)?;
        }
        ShellEvent::StopReported { stop_id, outcome } => {
            writer.write_u64(stop_id)?;
            writer.write_u8(outcome.to_wire())?;
        }
        ShellEvent::Configure { width, height } => {
            writer.write_u32(width)?;
            writer.write_u32(height)?;
        }
    }
    Ok(())
}

pub(crate) fn decode_shell_request_body(
    interface: InterfaceId,
    version: u32,
    opcode: u16,
    reader: &mut WireReader<'_>,
) -> Result<ShellRequest, ViolationReason> {
    match (interface, opcode) {
        (InterfaceId::ShellManager, shell_manager_req::CREATE_SHELL_SURFACE) => {
            let queued_before = reader.read_u64()?;
            let new_id = ObjectId::new(reader.read_u32()?)?;
            let obj_version = reader.read_u32()?;
            if obj_version == 0 {
                return Err(ViolationReason::OutOfRange);
            }
            let surface = ObjectId::new(reader.read_u32()?)?;
            let role = ShellSurfaceRole::from_wire(reader.read_u8()?)?;
            Ok(ShellRequest::CreateShellSurface {
                queued_before,
                new_id,
                version: obj_version,
                surface,
                role,
            })
        }
        (InterfaceId::ShellManager, shell_manager_req::ACTIVATE_VIEW) => {
            let queued_before = reader.read_u64()?;
            let view_id = reader.read_u64()?;
            if view_id == 0 {
                return Err(ViolationReason::OutOfRange);
            }
            Ok(ShellRequest::ActivateView {
                queued_before,
                view_id,
            })
        }
        (InterfaceId::ShellManager, shell_manager_req::REQUEST_STOP) => {
            let queued_before = reader.read_u64()?;
            let session_id = reader.read_u64()?;
            let scope = ShellStopScope::from_wire(reader.read_u8()?)?;
            Ok(ShellRequest::RequestStop {
                queued_before,
                session_id,
                scope,
            })
        }
        (InterfaceId::ShellManager, shell_manager_req::DESTROY) => Ok(ShellRequest::DestroyManager),
        (InterfaceId::ShellManager, shell_manager_req::FOCUS_VIEW) if version >= 2 => {
            let queued_before = reader.read_u64()?;
            let view_id = reader.read_u64()?;
            if view_id == 0 {
                return Err(ViolationReason::OutOfRange);
            }
            Ok(ShellRequest::FocusView {
                queued_before,
                view_id,
            })
        }
        (InterfaceId::ShellManager, shell_manager_req::ADD_LOGICAL_OUTPUT) if version >= 2 => {
            let queued_before = reader.read_u64()?;
            let x = reader.read_u32()?;
            let y = reader.read_u32()?;
            let width = reader.read_u32()?;
            let height = reader.read_u32()?;
            let transform = OutputTransform::from_wire(reader.read_u8()?)?;
            let scale_num = reader.read_u32()?;
            let scale_den = reader.read_u32()?;
            if scale_num == 0 || scale_den == 0 {
                return Err(ViolationReason::OutOfRange);
            }
            Ok(ShellRequest::AddLogicalOutput {
                queued_before,
                x,
                y,
                width,
                height,
                transform,
                scale_num,
                scale_den,
            })
        }
        (InterfaceId::ShellManager, shell_manager_req::REMOVE_LOGICAL_OUTPUT) if version >= 2 => {
            let queued_before = reader.read_u64()?;
            let output_id = reader.read_u32()?;
            if output_id == 0 {
                return Err(ViolationReason::OutOfRange);
            }
            Ok(ShellRequest::RemoveLogicalOutput {
                queued_before,
                output_id,
            })
        }
        (InterfaceId::ShellSurface, shell_surface_req::SET_PLACEMENT) => {
            let queued_before = reader.read_u64()?;
            let layer = ShellLayer::from_wire(reader.read_u8()?)?;
            let x = reader.read_u32()?;
            let y = reader.read_u32()?;
            let width = reader.read_u32()?;
            let height = reader.read_u32()?;
            if version >= 2 {
                let output_id = reader.read_u32()?;
                Ok(ShellRequest::SetPlacementV2 {
                    queued_before,
                    layer,
                    x,
                    y,
                    width,
                    height,
                    output_id,
                })
            } else {
                Ok(ShellRequest::SetPlacement {
                    queued_before,
                    layer,
                    x,
                    y,
                    width,
                    height,
                })
            }
        }
        (InterfaceId::ShellSurface, shell_surface_req::DESTROY) => Ok(ShellRequest::DestroySurface),
        (InterfaceId::ShellSurface, shell_surface_req::SET_VISIBLE) if version >= 2 => {
            let queued_before = reader.read_u64()?;
            let visible = reader.read_bool()?;
            Ok(ShellRequest::SetVisible {
                queued_before,
                visible,
            })
        }
        (InterfaceId::ShellSurface, shell_surface_req::SET_LAYER) if version >= 2 => {
            let queued_before = reader.read_u64()?;
            let layer = ShellLayer::from_wire(reader.read_u8()?)?;
            Ok(ShellRequest::SetLayer {
                queued_before,
                layer,
            })
        }
        _ => Err(ViolationReason::UnknownOperation),
    }
}

pub(crate) fn decode_shell_event_body(
    interface: InterfaceId,
    version: u32,
    opcode: u16,
    reader: &mut WireReader<'_>,
) -> Result<ShellEvent, ViolationReason> {
    match (interface, opcode) {
        (InterfaceId::ShellManager, shell_manager_evt::VIEW_APPEARED) => {
            let view_id = reader.read_u64()?;
            let session_id = reader.read_u64()?;
            let role = ShellViewRole::from_wire(reader.read_u8()?)?;
            if view_id == 0 || session_id == 0 {
                return Err(ViolationReason::OutOfRange);
            }
            Ok(ShellEvent::ViewAppeared {
                view_id,
                session_id,
                role,
            })
        }
        (InterfaceId::ShellManager, shell_manager_evt::VIEW_DISAPPEARED) => {
            let view_id = reader.read_u64()?;
            let session_id = reader.read_u64()?;
            if view_id == 0 || session_id == 0 {
                return Err(ViolationReason::OutOfRange);
            }
            Ok(ShellEvent::ViewDisappeared {
                view_id,
                session_id,
            })
        }
        (InterfaceId::ShellManager, shell_manager_evt::ACTIVE_VIEW_CHANGED) => {
            let view_id = reader.read_u64()?;
            let session_id = reader.read_u64()?;
            let focus_gen = reader.read_u64()?;
            if (view_id == 0) != (session_id == 0) {
                return Err(ViolationReason::OutOfRange);
            }
            Ok(ShellEvent::ActiveViewChanged {
                view_id,
                session_id,
                focus_gen,
            })
        }
        (InterfaceId::ShellManager, shell_manager_evt::STOP_REPORTED) => {
            let stop_id = reader.read_u64()?;
            let outcome = ShellStopOutcome::from_wire(reader.read_u8()?)?;
            Ok(ShellEvent::StopReported { stop_id, outcome })
        }
        (InterfaceId::ShellManager, shell_manager_evt::VIEW_READY) if version >= 2 => {
            let view_id = reader.read_u64()?;
            let session_id = reader.read_u64()?;
            if view_id == 0 || session_id == 0 {
                return Err(ViolationReason::OutOfRange);
            }
            Ok(ShellEvent::ViewReady {
                view_id,
                session_id,
            })
        }
        (InterfaceId::ShellManager, shell_manager_evt::VIEW_UNRESPONSIVE) if version >= 2 => {
            let view_id = reader.read_u64()?;
            let session_id = reader.read_u64()?;
            if view_id == 0 || session_id == 0 {
                return Err(ViolationReason::OutOfRange);
            }
            Ok(ShellEvent::ViewUnresponsive {
                view_id,
                session_id,
            })
        }
        (InterfaceId::ShellManager, shell_manager_evt::VIEW_RECOVERED) if version >= 2 => {
            let view_id = reader.read_u64()?;
            let session_id = reader.read_u64()?;
            if view_id == 0 || session_id == 0 {
                return Err(ViolationReason::OutOfRange);
            }
            Ok(ShellEvent::ViewRecovered {
                view_id,
                session_id,
            })
        }
        (InterfaceId::ShellManager, shell_manager_evt::APP_DIALOG_REQUESTED) if version >= 2 => {
            let view_id = reader.read_u64()?;
            let session_id = reader.read_u64()?;
            if view_id == 0 || session_id == 0 {
                return Err(ViolationReason::OutOfRange);
            }
            let parent_view_id = reader.read_u64()?;
            let modal = reader.read_bool()?;
            Ok(ShellEvent::AppDialogRequested {
                view_id,
                session_id,
                parent_view_id,
                modal,
            })
        }
        (InterfaceId::ShellSurface, shell_surface_evt::CONFIGURE) => {
            let width = reader.read_u32()?;
            let height = reader.read_u32()?;
            Ok(ShellEvent::Configure { width, height })
        }
        _ => Err(ViolationReason::UnknownOperation),
    }
}

#[cfg(test)]
mod tests {
    use kosmo_types::{Epoch, PixelFormat};

    use super::*;
    use crate::bounds::{MAX_FRAME, PROTOCOL_MAJOR};
    use crate::codec::{decode_event, decode_request, encode_event, encode_request};
    use crate::error::{CallError, QuotaKind, ReplyStatus};
    use crate::messages::{Event, Request};
    use crate::session::{
        DispatchOutcome, ObjectTable, ServerConfig, SessionNegotiator, SessionPhase, SessionRole,
    };
    use crate::types::DamageRectList;
    use crate::wire::FrameHeader;

    fn oid(raw: u32) -> ObjectId {
        ObjectId::new(raw).unwrap()
    }

    fn shell_table() -> ObjectTable {
        let mut table = ObjectTable::with_session(1).unwrap();
        table
            .insert_client(oid(2), InterfaceId::ShellManager, 1)
            .unwrap();
        table
            .insert_client(oid(3), InterfaceId::ShellSurface, 1)
            .unwrap();
        table
    }

    fn assert_shell_req_roundtrip(req: ShellRequest, expected_len: usize) {
        let table = shell_table();
        let target = match req.interface() {
            InterfaceId::ShellManager => oid(2),
            InterfaceId::ShellSurface => oid(3),
            other => panic!("unexpected shell interface: {other:?}"),
        };
        let wrapped = Request::Shell(req);
        assert_eq!(wrapped.validate_memory_objects(0), Ok(()));
        assert_eq!(
            wrapped.validate_memory_objects(1),
            Err(CallError::InvalidArgument)
        );
        let mut buf = [0_u8; MAX_FRAME];
        let len = encode_request(target, &wrapped, &mut buf).unwrap();
        assert_eq!(len, expected_len);
        let frame = &buf[..len];
        let decoded = decode_request(frame, &table).unwrap();
        assert_eq!(decoded.object, target);
        assert_eq!(decoded.request, wrapped);

        let mut reencoded = [0_u8; MAX_FRAME];
        let relen = encode_request(decoded.object, &decoded.request, &mut reencoded).unwrap();
        assert_eq!(&reencoded[..relen], frame);
    }

    fn assert_shell_evt_roundtrip(evt: ShellEvent, expected_len: usize) {
        let table = shell_table();
        let source = match evt.interface() {
            InterfaceId::ShellManager => oid(2),
            InterfaceId::ShellSurface => oid(3),
            other => panic!("unexpected shell interface: {other:?}"),
        };
        assert_eq!(evt.path(), DeliveryPath::EventReserved);
        let wrapped = Event::Shell(evt);
        let mut buf = [0_u8; MAX_FRAME];
        let len = encode_event(source, &wrapped, &mut buf).unwrap();
        assert_eq!(len, expected_len);
        let frame = &buf[..len];
        let decoded = decode_event(frame, &table).unwrap();
        assert_eq!(decoded.object, source);
        assert_eq!(decoded.event, wrapped);

        let mut reencoded = [0_u8; MAX_FRAME];
        let relen = encode_event(decoded.object, &decoded.event, &mut reencoded).unwrap();
        assert_eq!(&reencoded[..relen], frame);
    }

    #[test]
    fn roundtrip_all_eleven_shell_extension_messages() {
        assert_eq!(SHELL_EXTENSION_OBJECT_COUNT, 2);
        assert_eq!(SHELL_EXTENSION_MESSAGE_COUNT, 11);
        assert_eq!(InterfaceId::ALL.len(), 6);
        assert_eq!(InterfaceId::SHELL_EXTENSION_ALL.len(), 2);
        assert_eq!(InterfaceId::ALL_DEFINED.len(), 8);
        assert!(InterfaceId::ShellManager.is_extension());
        assert!(!InterfaceId::ShellManager.is_core());
        assert!(InterfaceId::ShellSurface.is_extension());
        assert!(!InterfaceId::ShellSurface.is_core());
        assert_eq!(
            InterfaceId::from_core_raw(0x0100),
            Err(ViolationReason::OutOfRange)
        );
        assert_eq!(
            InterfaceId::from_core_raw(0x0101),
            Err(ViolationReason::OutOfRange)
        );

        assert_shell_req_roundtrip(
            ShellRequest::CreateShellSurface {
                queued_before: 1,
                new_id: oid(10),
                version: 1,
                surface: oid(5),
                role: ShellSurfaceRole::StatusBar,
            },
            32,
        );
        assert_shell_req_roundtrip(
            ShellRequest::ActivateView {
                queued_before: 0x0102_0304_0506_0708,
                view_id: 0x0123_4567_89AB_CDEF,
            },
            24,
        );
        assert_shell_req_roundtrip(
            ShellRequest::RequestStop {
                queued_before: 3,
                session_id: 0,
                scope: ShellStopScope::FocusedJobs,
            },
            28,
        );
        assert_shell_req_roundtrip(
            ShellRequest::RequestStop {
                queued_before: 3,
                session_id: 9,
                scope: ShellStopScope::FocusedJobs,
            },
            28,
        );
        assert_shell_req_roundtrip(ShellRequest::DestroyManager, 8);
        assert_shell_req_roundtrip(
            ShellRequest::SetPlacement {
                queued_before: 4,
                layer: ShellLayer::Shell,
                x: 0,
                y: 0,
                width: 800,
                height: 24,
            },
            36,
        );
        assert_shell_req_roundtrip(ShellRequest::DestroySurface, 8);

        assert_shell_evt_roundtrip(
            ShellEvent::ViewAppeared {
                view_id: 1,
                session_id: 2,
                role: ShellViewRole::Application,
            },
            28,
        );
        assert_shell_evt_roundtrip(
            ShellEvent::ViewDisappeared {
                view_id: 1,
                session_id: 2,
            },
            24,
        );
        assert_shell_evt_roundtrip(
            ShellEvent::ActiveViewChanged {
                view_id: 1,
                session_id: 2,
                focus_gen: 0x0123_4567_89AB_CDEF,
            },
            32,
        );
        assert_shell_evt_roundtrip(
            ShellEvent::ActiveViewChanged {
                view_id: 0,
                session_id: 0,
                focus_gen: 8,
            },
            32,
        );
        assert_shell_evt_roundtrip(
            ShellEvent::StopReported {
                stop_id: 11,
                outcome: ShellStopOutcome::Accepted,
            },
            20,
        );
        assert_shell_evt_roundtrip(
            ShellEvent::Configure {
                width: 800,
                height: 24,
            },
            16,
        );
    }

    #[test]
    fn invalid_shell_fields_return_out_of_range() {
        let mut buf = [0_u8; MAX_FRAME];
        let table = shell_table();

        // Version 0 on CreateShellSurface
        assert_eq!(
            encode_request(
                oid(2),
                &Request::Shell(ShellRequest::CreateShellSurface {
                    queued_before: 0,
                    new_id: oid(10),
                    version: 0,
                    surface: oid(5),
                    role: ShellSurfaceRole::StatusBar,
                }),
                &mut buf,
            ),
            Err(EncodeError::InvalidField(ViolationReason::OutOfRange))
        );

        // view_id == 0 on ActivateView
        assert_eq!(
            encode_request(
                oid(2),
                &Request::Shell(ShellRequest::ActivateView {
                    queued_before: 0,
                    view_id: 0,
                }),
                &mut buf,
            ),
            Err(EncodeError::InvalidField(ViolationReason::OutOfRange))
        );

        // Zero view_id or session_id on ViewAppeared / ViewDisappeared
        assert_eq!(
            encode_event(
                oid(2),
                &Event::Shell(ShellEvent::ViewAppeared {
                    view_id: 0,
                    session_id: 1,
                    role: ShellViewRole::Application,
                }),
                &mut buf,
            ),
            Err(EncodeError::InvalidField(ViolationReason::OutOfRange))
        );
        assert_eq!(
            encode_event(
                oid(2),
                &Event::Shell(ShellEvent::ViewDisappeared {
                    view_id: 1,
                    session_id: 0,
                }),
                &mut buf,
            ),
            Err(EncodeError::InvalidField(ViolationReason::OutOfRange))
        );

        // Mismatched zero/nonzero pair on ActiveViewChanged
        assert_eq!(
            encode_event(
                oid(2),
                &Event::Shell(ShellEvent::ActiveViewChanged {
                    view_id: 1,
                    session_id: 0,
                    focus_gen: 1,
                }),
                &mut buf,
            ),
            Err(EncodeError::InvalidField(ViolationReason::OutOfRange))
        );
        assert_eq!(
            encode_event(
                oid(2),
                &Event::Shell(ShellEvent::ActiveViewChanged {
                    view_id: 0,
                    session_id: 2,
                    focus_gen: 1,
                }),
                &mut buf,
            ),
            Err(EncodeError::InvalidField(ViolationReason::OutOfRange))
        );

        // Unknown enum wire discriminants decode as OutOfRange
        let mut raw = [0_u8; 32];
        FrameHeader {
            object: 2,
            opcode: shell_manager_req::CREATE_SHELL_SURFACE,
            length: 32,
        }
        .write(&mut raw)
        .unwrap();
        raw[16..20].copy_from_slice(&10_u32.to_le_bytes()); // new_id
        raw[20..24].copy_from_slice(&1_u32.to_le_bytes()); // version
        raw[24..28].copy_from_slice(&5_u32.to_le_bytes()); // surface
        raw[28..32].copy_from_slice(&9_u32.to_le_bytes()); // invalid role
        assert_eq!(
            decode_request(&raw, &table),
            Err(ViolationReason::OutOfRange)
        );

        let mut raw_evt = [0_u8; 20];
        FrameHeader {
            object: 2,
            opcode: shell_manager_evt::STOP_REPORTED,
            length: 20,
        }
        .write(&mut raw_evt)
        .unwrap();
        raw_evt[16..20].copy_from_slice(&9_u32.to_le_bytes()); // invalid outcome
        assert_eq!(
            decode_event(&raw_evt, &table),
            Err(ViolationReason::OutOfRange)
        );
    }

    fn establish(role: SessionRole, supports_ext: bool) -> (SessionNegotiator, Event) {
        let mut cfg = ServerConfig::v0_default(Epoch::new(1));
        cfg.supports_shell_extension = supports_ext;
        let mut neg = SessionNegotiator::new(cfg, role);
        let out = neg.handle_request(
            ObjectId::SESSION,
            Request::Hello {
                queued_before: 0,
                major: PROTOCOL_MAJOR,
                session_version: 1,
            },
            0,
            0,
        );
        match out {
            DispatchOutcome::Welcome(ev) => (neg, ev),
            other => panic!("expected Welcome, got {other:?}"),
        }
    }

    #[test]
    fn welcome_role_filtering_offers_shell_manager_only_to_shell_sessions() {
        let (_, app_welcome) = establish(SessionRole::APPLICATION, true);
        match app_welcome {
            Event::Welcome { interfaces, .. } => {
                assert_eq!(interfaces.len(), 6);
                assert_eq!(interfaces.version_of(InterfaceId::ShellManager), None);
            }
            other => panic!("unexpected: {other:?}"),
        }

        let (_, restricted_welcome) = establish(SessionRole::RESTRICTED, true);
        match restricted_welcome {
            Event::Welcome { interfaces, .. } => {
                assert_eq!(interfaces.len(), 6);
                assert_eq!(interfaces.version_of(InterfaceId::ShellManager), None);
            }
            other => panic!("unexpected: {other:?}"),
        }

        let (_, shell_welcome) = establish(SessionRole::SHELL, true);
        match shell_welcome {
            Event::Welcome { interfaces, .. } => {
                assert_eq!(interfaces.len(), 7);
                assert_eq!(
                    interfaces.version_of(InterfaceId::ShellManager),
                    Some(SHELL_MANAGER_VERSION)
                );
                assert_eq!(interfaces.version_of(InterfaceId::ShellSurface), None);
            }
            other => panic!("unexpected: {other:?}"),
        }

        let (_, shell_disabled) = establish(SessionRole::SHELL, false);
        match shell_disabled {
            Event::Welcome { interfaces, .. } => {
                assert_eq!(interfaces.len(), 6);
                assert_eq!(interfaces.version_of(InterfaceId::ShellManager), None);
            }
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn non_shell_bind_in_extension_range_returns_permission_denied_without_consuming_id() {
        for role in [SessionRole::APPLICATION, SessionRole::RESTRICTED] {
            let (mut neg, _) = establish(role, true);
            for raw_iface in [0x0100_u16, 0x0101, 0x0102, 0x01FF] {
                let out = neg.handle_request(
                    ObjectId::SESSION,
                    Request::Bind {
                        queued_before: 0,
                        interface: raw_iface,
                        version: 1,
                        new_id: oid(2),
                    },
                    0,
                    0,
                );
                assert_eq!(
                    out,
                    DispatchOutcome::Reply {
                        event: Event::Reply {
                            status: ReplyStatus::Error(CallError::PermissionDenied),
                            detail: u32::from(raw_iface),
                        },
                        close_connection: false,
                    }
                );
                assert_eq!(neg.phase(), SessionPhase::Established);
                assert_eq!(neg.object_table().last_client_id(), 1);
            }
        }
    }

    #[test]
    fn shell_bind_lifecycle_duplicates_placement_validation_and_surface_commits() {
        let (mut neg, _) = establish(SessionRole::SHELL, true);

        // Direct Bind(0x0101 ShellSurface) is rejected as InvalidArgument.
        assert_eq!(
            neg.handle_request(
                ObjectId::SESSION,
                Request::Bind {
                    queued_before: 0,
                    interface: 0x0101,
                    version: 1,
                    new_id: oid(2),
                },
                0,
                0,
            ),
            DispatchOutcome::Reply {
                event: Event::Reply {
                    status: ReplyStatus::Error(CallError::InvalidArgument),
                    detail: 0,
                },
                close_connection: false,
            }
        );

        // Unassigned extension slot returns Unsupported.
        assert_eq!(
            neg.handle_request(
                ObjectId::SESSION,
                Request::Bind {
                    queued_before: 0,
                    interface: 0x0102,
                    version: 1,
                    new_id: oid(2),
                },
                0,
                0,
            ),
            DispatchOutcome::Reply {
                event: Event::Reply {
                    status: ReplyStatus::Error(CallError::Unsupported),
                    detail: 0x0102,
                },
                close_connection: false,
            }
        );

        // Bind ShellManager succeeds.
        assert_eq!(
            neg.handle_request(
                ObjectId::SESSION,
                Request::Bind {
                    queued_before: 0,
                    interface: 0x0100,
                    version: 1,
                    new_id: oid(2),
                },
                0,
                0,
            ),
            DispatchOutcome::Reply {
                event: Event::Reply {
                    status: ReplyStatus::Ok,
                    detail: 0,
                },
                close_connection: false,
            }
        );

        // Duplicate Bind(ShellManager) triggers StateViolation on a clone.
        let mut dup_probe = neg;
        assert!(matches!(
            dup_probe.handle_request(
                ObjectId::SESSION,
                Request::Bind {
                    queued_before: 0,
                    interface: 0x0100,
                    version: 1,
                    new_id: oid(3),
                },
                0,
                0,
            ),
            DispatchOutcome::Violation(Event::Violation {
                reason: ViolationReason::StateViolation,
                ..
            })
        ));

        // Create surface + buffer + shell surface.
        assert!(matches!(
            neg.handle_request(
                ObjectId::SESSION,
                Request::CreateSurface {
                    queued_before: 0,
                    new_id: oid(3),
                    version: 1,
                },
                0,
                0,
            ),
            DispatchOutcome::Reply {
                event: Event::Reply {
                    status: ReplyStatus::Ok,
                    ..
                },
                ..
            }
        ));
        assert!(matches!(
            neg.handle_request(
                ObjectId::SESSION,
                Request::CreateBuffer {
                    queued_before: 0,
                    new_id: oid(4),
                    version: 1,
                    width: 16,
                    height: 16,
                    stride: 64,
                    format: PixelFormat::Rgba8Premul,
                },
                1,
                1024,
            ),
            DispatchOutcome::Reply {
                event: Event::Reply {
                    status: ReplyStatus::Ok,
                    ..
                },
                ..
            }
        ));
        assert!(matches!(
            neg.handle_request(
                oid(2),
                Request::Shell(ShellRequest::CreateShellSurface {
                    queued_before: 0,
                    new_id: oid(5),
                    version: 1,
                    surface: oid(3),
                    role: ShellSurfaceRole::StatusBar,
                }),
                0,
                0,
            ),
            DispatchOutcome::Reply {
                event: Event::Reply {
                    status: ReplyStatus::Ok,
                    ..
                },
                ..
            }
        ));

        // SetPlacement rejects non-Shell layers (including Trusted) with PermissionDenied, keeping session open.
        for bad_layer in [
            ShellLayer::Background,
            ShellLayer::Application,
            ShellLayer::Overlay,
            ShellLayer::Trusted,
        ] {
            assert_eq!(
                neg.handle_request(
                    oid(5),
                    Request::Shell(ShellRequest::SetPlacement {
                        queued_before: 0,
                        layer: bad_layer,
                        x: 0,
                        y: 0,
                        width: 800,
                        height: 24,
                    }),
                    0,
                    0,
                ),
                DispatchOutcome::Reply {
                    event: Event::Reply {
                        status: ReplyStatus::Error(CallError::PermissionDenied),
                        detail: 0x0101,
                    },
                    close_connection: false,
                }
            );
            assert_eq!(neg.phase(), SessionPhase::Established);
        }

        // Zero width or height returns InvalidArgument, keeping session open.
        assert_eq!(
            neg.handle_request(
                oid(5),
                Request::Shell(ShellRequest::SetPlacement {
                    queued_before: 0,
                    layer: ShellLayer::Shell,
                    x: 0,
                    y: 0,
                    width: 0,
                    height: 24,
                }),
                0,
                0,
            ),
            DispatchOutcome::Reply {
                event: Event::Reply {
                    status: ReplyStatus::Error(CallError::InvalidArgument),
                    detail: 0,
                },
                close_connection: false,
            }
        );

        // Valid placement in Shell layer succeeds.
        assert_eq!(
            neg.handle_request(
                oid(5),
                Request::Shell(ShellRequest::SetPlacement {
                    queued_before: 0,
                    layer: ShellLayer::Shell,
                    x: 0,
                    y: 0,
                    width: 800,
                    height: 24,
                }),
                0,
                0,
            ),
            DispatchOutcome::Reply {
                event: Event::Reply {
                    status: ReplyStatus::Ok,
                    detail: 0,
                },
                close_connection: false,
            }
        );

        // Surface.Commit works for a Surface with ShellSurface role.
        assert_eq!(
            neg.handle_request(
                oid(3),
                Request::SurfaceCommit {
                    seq: 1,
                    buffer: oid(4),
                    damage: DamageRectList::new(),
                },
                0,
                0,
            ),
            DispatchOutcome::Accepted
        );
        assert!(neg.release_buffer(oid(4)));

        // ShellManager.Destroy removes manager while preserving existing ShellSurface.
        assert_eq!(
            neg.handle_request(oid(2), Request::Shell(ShellRequest::DestroyManager), 0, 0),
            DispatchOutcome::Accepted
        );
        assert_eq!(neg.object_table().get(oid(2)), None);
        assert_eq!(
            neg.object_table().get(oid(5)),
            Some((InterfaceId::ShellSurface, 1))
        );

        // Surface.Destroy cascades to ShellSurface.
        assert_eq!(
            neg.handle_request(oid(3), Request::SurfaceDestroy, 0, 0),
            DispatchOutcome::Accepted
        );
        assert_eq!(neg.object_table().get(oid(3)), None);
        assert_eq!(neg.object_table().get(oid(5)), None);
    }

    #[test]
    fn decode_invalid_shell_frames_return_expected_violations() {
        let table = shell_table();

        // CreateShellSurface: version == 0, new_id == 0, surface == 0, invalid role, nonzero upper bits.
        let make_create_shell = |new_id: u32, version: u32, surface: u32, role_word: u32| {
            let mut raw = [0_u8; 32];
            FrameHeader {
                object: 2,
                opcode: shell_manager_req::CREATE_SHELL_SURFACE,
                length: 32,
            }
            .write(&mut raw)
            .unwrap();
            raw[16..20].copy_from_slice(&new_id.to_le_bytes());
            raw[20..24].copy_from_slice(&version.to_le_bytes());
            raw[24..28].copy_from_slice(&surface.to_le_bytes());
            raw[28..32].copy_from_slice(&role_word.to_le_bytes());
            raw
        };
        for raw in [
            make_create_shell(10, 0, 5, 1),           // version == 0
            make_create_shell(0, 1, 5, 1),            // new_id == 0
            make_create_shell(10, 1, 0, 1),           // surface == 0
            make_create_shell(10, 1, 5, 0),           // unknown role 0
            make_create_shell(10, 1, 5, 4),           // unknown role 4
            make_create_shell(10, 1, 5, 0x0000_0101), // nonzero upper 24 bits on u8 enum word
        ] {
            assert_eq!(
                decode_request(&raw, &table),
                Err(ViolationReason::OutOfRange)
            );
        }

        // ActivateView: view_id == 0.
        let mut raw_act = [0_u8; 24];
        FrameHeader {
            object: 2,
            opcode: shell_manager_req::ACTIVATE_VIEW,
            length: 24,
        }
        .write(&mut raw_act)
        .unwrap();
        assert_eq!(
            decode_request(&raw_act, &table),
            Err(ViolationReason::OutOfRange)
        );

        // RequestStop: invalid scope and nonzero upper 24 bits.
        for scope_word in [0_u32, 2, 0x0000_0101] {
            let mut raw_stop = [0_u8; 28];
            FrameHeader {
                object: 2,
                opcode: shell_manager_req::REQUEST_STOP,
                length: 28,
            }
            .write(&mut raw_stop)
            .unwrap();
            raw_stop[24..28].copy_from_slice(&scope_word.to_le_bytes());
            assert_eq!(
                decode_request(&raw_stop, &table),
                Err(ViolationReason::OutOfRange)
            );
        }

        // SetPlacement: invalid layer and nonzero upper 24 bits.
        for layer_word in [5_u32, 0x0000_0102] {
            let mut raw_place = [0_u8; 36];
            FrameHeader {
                object: 3,
                opcode: shell_surface_req::SET_PLACEMENT,
                length: 36,
            }
            .write(&mut raw_place)
            .unwrap();
            raw_place[16..20].copy_from_slice(&layer_word.to_le_bytes());
            assert_eq!(
                decode_request(&raw_place, &table),
                Err(ViolationReason::OutOfRange)
            );
        }

        // ViewAppeared: view_id == 0, session_id == 0, invalid ShellViewRole, nonzero upper 24 bits.
        let make_appeared = |view_id: u64, session_id: u64, role_word: u32| {
            let mut raw = [0_u8; 28];
            FrameHeader {
                object: 2,
                opcode: shell_manager_evt::VIEW_APPEARED,
                length: 28,
            }
            .write(&mut raw)
            .unwrap();
            raw[8..16].copy_from_slice(&view_id.to_le_bytes());
            raw[16..24].copy_from_slice(&session_id.to_le_bytes());
            raw[24..28].copy_from_slice(&role_word.to_le_bytes());
            raw
        };
        for raw in [
            make_appeared(0, 1, 1),
            make_appeared(1, 0, 1),
            make_appeared(1, 1, 0),
            make_appeared(1, 1, 3),
            make_appeared(1, 1, 0x0000_0101),
        ] {
            assert_eq!(decode_event(&raw, &table), Err(ViolationReason::OutOfRange));
        }

        // ViewDisappeared: view_id == 0 and session_id == 0.
        for (view_id, session_id) in [(0_u64, 1_u64), (1, 0)] {
            let mut raw = [0_u8; 24];
            FrameHeader {
                object: 2,
                opcode: shell_manager_evt::VIEW_DISAPPEARED,
                length: 24,
            }
            .write(&mut raw)
            .unwrap();
            raw[8..16].copy_from_slice(&view_id.to_le_bytes());
            raw[16..24].copy_from_slice(&session_id.to_le_bytes());
            assert_eq!(decode_event(&raw, &table), Err(ViolationReason::OutOfRange));
        }

        // ActiveViewChanged: mismatched (0, nonzero) and (nonzero, 0).
        for (view_id, session_id) in [(0_u64, 2_u64), (1, 0)] {
            let mut raw = [0_u8; 32];
            FrameHeader {
                object: 2,
                opcode: shell_manager_evt::ACTIVE_VIEW_CHANGED,
                length: 32,
            }
            .write(&mut raw)
            .unwrap();
            raw[8..16].copy_from_slice(&view_id.to_le_bytes());
            raw[16..24].copy_from_slice(&session_id.to_le_bytes());
            raw[24..32].copy_from_slice(&1_u64.to_le_bytes());
            assert_eq!(decode_event(&raw, &table), Err(ViolationReason::OutOfRange));
        }

        // StopReported: unknown outcome and nonzero upper 24 bits.
        for outcome_word in [5_u32, 0x0000_0100] {
            let mut raw = [0_u8; 20];
            FrameHeader {
                object: 2,
                opcode: shell_manager_evt::STOP_REPORTED,
                length: 20,
            }
            .write(&mut raw)
            .unwrap();
            raw[16..20].copy_from_slice(&outcome_word.to_le_bytes());
            assert_eq!(decode_event(&raw, &table), Err(ViolationReason::OutOfRange));
        }

        // Unknown opcodes on ShellManager and ShellSurface (both Request and Event).
        for (obj, op) in [(2_u32, 4_u16), (3, 2)] {
            let mut raw = [0_u8; 8];
            FrameHeader {
                object: obj,
                opcode: op,
                length: 8,
            }
            .write(&mut raw)
            .unwrap();
            assert_eq!(
                decode_request(&raw, &table),
                Err(ViolationReason::UnknownOperation)
            );
        }
        for (obj, op) in [(2_u32, 4_u16), (3, 1)] {
            let mut raw = [0_u8; 8];
            FrameHeader {
                object: obj,
                opcode: op,
                length: 8,
            }
            .write(&mut raw)
            .unwrap();
            assert_eq!(
                decode_event(&raw, &table),
                Err(ViolationReason::UnknownOperation)
            );
        }

        // Truncated shell frames return Truncated.
        let mut trunc_req = [0_u8; 20];
        FrameHeader {
            object: 2,
            opcode: shell_manager_req::ACTIVATE_VIEW,
            length: 20,
        }
        .write(&mut trunc_req)
        .unwrap();
        assert_eq!(
            decode_request(&trunc_req, &table),
            Err(ViolationReason::Truncated)
        );
        let mut trunc_evt = [0_u8; 12];
        FrameHeader {
            object: 3,
            opcode: shell_surface_evt::CONFIGURE,
            length: 12,
        }
        .write(&mut trunc_evt)
        .unwrap();
        assert_eq!(
            decode_event(&trunc_evt, &table),
            Err(ViolationReason::Truncated)
        );

        // Trailing bytes on shell frames return TooLong.
        let mut long_req = [0_u8; 12];
        FrameHeader {
            object: 2,
            opcode: shell_manager_req::DESTROY,
            length: 12,
        }
        .write(&mut long_req)
        .unwrap();
        assert_eq!(
            decode_request(&long_req, &table),
            Err(ViolationReason::TooLong)
        );
        let mut long_evt = [0_u8; 20];
        FrameHeader {
            object: 3,
            opcode: shell_surface_evt::CONFIGURE,
            length: 20,
        }
        .write(&mut long_evt)
        .unwrap();
        assert_eq!(
            decode_event(&long_evt, &table),
            Err(ViolationReason::TooLong)
        );
    }

    #[test]
    fn shell_negotiator_negative_paths_and_attachments() {
        // Bind(0x0100) version > 1 returns Unsupported(0x0100).
        let (mut neg, _) = establish(SessionRole::SHELL, true);
        assert_eq!(
            neg.handle_request(
                ObjectId::SESSION,
                Request::Bind {
                    queued_before: 0,
                    interface: 0x0100,
                    version: 2,
                    new_id: oid(2),
                },
                0,
                0,
            ),
            DispatchOutcome::Reply {
                event: Event::Reply {
                    status: ReplyStatus::Error(CallError::Unsupported),
                    detail: 0x0100,
                },
                close_connection: false,
            }
        );

        // Bind(0x0100) with force_oom returns OutOfMemory.
        neg.set_force_oom(true);
        assert_eq!(
            neg.handle_request(
                ObjectId::SESSION,
                Request::Bind {
                    queued_before: 0,
                    interface: 0x0100,
                    version: 1,
                    new_id: oid(2),
                },
                0,
                0,
            ),
            DispatchOutcome::Reply {
                event: Event::Reply {
                    status: ReplyStatus::Error(CallError::OutOfMemory),
                    detail: 0,
                },
                close_connection: false,
            }
        );
        neg.set_force_oom(false);

        // Bind ShellManager + create two surfaces + buffer for subsequent checks.
        assert!(matches!(
            neg.handle_request(
                ObjectId::SESSION,
                Request::Bind {
                    queued_before: 0,
                    interface: 0x0100,
                    version: 1,
                    new_id: oid(2),
                },
                0,
                0,
            ),
            DispatchOutcome::Reply {
                event: Event::Reply {
                    status: ReplyStatus::Ok,
                    ..
                },
                ..
            }
        ));
        assert!(matches!(
            neg.handle_request(
                ObjectId::SESSION,
                Request::CreateSurface {
                    queued_before: 0,
                    new_id: oid(3),
                    version: 1,
                },
                0,
                0,
            ),
            DispatchOutcome::Reply {
                event: Event::Reply {
                    status: ReplyStatus::Ok,
                    ..
                },
                ..
            }
        ));
        assert!(matches!(
            neg.handle_request(
                ObjectId::SESSION,
                Request::CreateBuffer {
                    queued_before: 0,
                    new_id: oid(4),
                    version: 1,
                    width: 8,
                    height: 8,
                    stride: 32,
                    format: PixelFormat::Rgba8Premul,
                },
                1,
                256,
            ),
            DispatchOutcome::Reply {
                event: Event::Reply {
                    status: ReplyStatus::Ok,
                    ..
                },
                ..
            }
        ));

        // CreateShellSurface version > 1 -> Unsupported(0x0101).
        assert_eq!(
            neg.handle_request(
                oid(2),
                Request::Shell(ShellRequest::CreateShellSurface {
                    queued_before: 0,
                    new_id: oid(5),
                    version: 2,
                    surface: oid(3),
                    role: ShellSurfaceRole::StatusBar,
                }),
                0,
                0,
            ),
            DispatchOutcome::Reply {
                event: Event::Reply {
                    status: ReplyStatus::Error(CallError::Unsupported),
                    detail: 0x0101,
                },
                close_connection: false,
            }
        );

        // CreateShellSurface with force_oom -> OutOfMemory.
        neg.set_force_oom(true);
        assert_eq!(
            neg.handle_request(
                oid(2),
                Request::Shell(ShellRequest::CreateShellSurface {
                    queued_before: 0,
                    new_id: oid(5),
                    version: 1,
                    surface: oid(3),
                    role: ShellSurfaceRole::StatusBar,
                }),
                0,
                0,
            ),
            DispatchOutcome::Reply {
                event: Event::Reply {
                    status: ReplyStatus::Error(CallError::OutOfMemory),
                    detail: 0,
                },
                close_connection: false,
            }
        );
        neg.set_force_oom(false);

        // CreateShellSurface with attached memory object -> Reply(InvalidArgument), session stays open.
        assert_eq!(
            neg.handle_request(
                oid(2),
                Request::Shell(ShellRequest::CreateShellSurface {
                    queued_before: 0,
                    new_id: oid(5),
                    version: 1,
                    surface: oid(3),
                    role: ShellSurfaceRole::StatusBar,
                }),
                1,
                256,
            ),
            DispatchOutcome::Reply {
                event: Event::Reply {
                    status: ReplyStatus::Error(CallError::InvalidArgument),
                    detail: 0,
                },
                close_connection: false,
            }
        );
        assert_eq!(neg.phase(), SessionPhase::Established);

        // Create ShellSurface successfully.
        assert!(matches!(
            neg.handle_request(
                oid(2),
                Request::Shell(ShellRequest::CreateShellSurface {
                    queued_before: 0,
                    new_id: oid(5),
                    version: 1,
                    surface: oid(3),
                    role: ShellSurfaceRole::StatusBar,
                }),
                0,
                0,
            ),
            DispatchOutcome::Reply {
                event: Event::Reply {
                    status: ReplyStatus::Ok,
                    ..
                },
                ..
            }
        ));

        // SetPlacement negative geometry checks: width == 0, height == 0, x+width overflow, y+height overflow.
        for (x, y, width, height) in [
            (0_u32, 0_u32, 0_u32, 24_u32),
            (0, 0, 800, 0),
            (u32::MAX, 0, 1, 24),
            (0, u32::MAX, 800, 1),
        ] {
            assert_eq!(
                neg.handle_request(
                    oid(5),
                    Request::Shell(ShellRequest::SetPlacement {
                        queued_before: 0,
                        layer: ShellLayer::Shell,
                        x,
                        y,
                        width,
                        height,
                    }),
                    0,
                    0,
                ),
                DispatchOutcome::Reply {
                    event: Event::Reply {
                        status: ReplyStatus::Error(CallError::InvalidArgument),
                        detail: 0,
                    },
                    close_connection: false,
                }
            );
            assert_eq!(neg.phase(), SessionPhase::Established);
        }

        // Attached memory object on a shell Call (SetPlacement) -> Reply(InvalidArgument).
        assert_eq!(
            neg.handle_request(
                oid(5),
                Request::Shell(ShellRequest::SetPlacement {
                    queued_before: 0,
                    layer: ShellLayer::Shell,
                    x: 0,
                    y: 0,
                    width: 800,
                    height: 24,
                }),
                1,
                64,
            ),
            DispatchOutcome::Reply {
                event: Event::Reply {
                    status: ReplyStatus::Error(CallError::InvalidArgument),
                    detail: 0,
                },
                close_connection: false,
            }
        );
        assert_eq!(neg.phase(), SessionPhase::Established);

        // Attached memory object on a queued shell request -> Violation(StateViolation).
        let mut attached_queued_probe = neg;
        assert!(matches!(
            attached_queued_probe.handle_request(
                oid(5),
                Request::Shell(ShellRequest::DestroySurface),
                1,
                64,
            ),
            DispatchOutcome::Violation(Event::Violation {
                reason: ViolationReason::StateViolation,
                ..
            })
        ));
        let mut attached_mgr_probe = neg;
        assert!(matches!(
            attached_mgr_probe.handle_request(
                oid(2),
                Request::Shell(ShellRequest::DestroyManager),
                1,
                64,
            ),
            DispatchOutcome::Violation(Event::Violation {
                reason: ViolationReason::StateViolation,
                ..
            })
        ));

        // ShellSurface.Destroy transitions surface to RoleLost:
        // subsequent Surface.Commit or CreateShellSurface on that surface triggers StateViolation.
        assert_eq!(
            neg.handle_request(oid(5), Request::Shell(ShellRequest::DestroySurface), 0, 0),
            DispatchOutcome::Accepted
        );
        let mut commit_after_destroy = neg;
        assert!(matches!(
            commit_after_destroy.handle_request(
                oid(3),
                Request::SurfaceCommit {
                    seq: 1,
                    buffer: oid(4),
                    damage: DamageRectList::new(),
                },
                0,
                0,
            ),
            DispatchOutcome::Violation(Event::Violation {
                reason: ViolationReason::StateViolation,
                ..
            })
        ));
        let mut reuse_role_lost = neg;
        assert!(matches!(
            reuse_role_lost.handle_request(
                oid(2),
                Request::Shell(ShellRequest::CreateShellSurface {
                    queued_before: 1,
                    new_id: oid(6),
                    version: 1,
                    surface: oid(3),
                    role: ShellSurfaceRole::Overlay,
                }),
                0,
                0,
            ),
            DispatchOutcome::Violation(Event::Violation {
                reason: ViolationReason::StateViolation,
                ..
            })
        ));

        // CreateShellSurface exceeding max_views returns QuotaExceeded(Views).
        let mut cfg = ServerConfig::v0_default(Epoch::new(1));
        cfg.quotas.max_views = 1;
        let mut quota_neg = SessionNegotiator::new(cfg, SessionRole::SHELL);
        assert!(matches!(
            quota_neg.handle_request(
                ObjectId::SESSION,
                Request::Hello {
                    queued_before: 0,
                    major: PROTOCOL_MAJOR,
                    session_version: 1,
                },
                0,
                0,
            ),
            DispatchOutcome::Welcome(_)
        ));
        for req in [
            Request::Bind {
                queued_before: 0,
                interface: 0x0100,
                version: 1,
                new_id: oid(2),
            },
            Request::CreateSurface {
                queued_before: 0,
                new_id: oid(3),
                version: 1,
            },
            Request::CreateSurface {
                queued_before: 0,
                new_id: oid(4),
                version: 1,
            },
        ] {
            assert!(matches!(
                quota_neg.handle_request(ObjectId::SESSION, req, 0, 0),
                DispatchOutcome::Reply {
                    event: Event::Reply {
                        status: ReplyStatus::Ok,
                        ..
                    },
                    ..
                }
            ));
        }
        assert!(matches!(
            quota_neg.handle_request(
                oid(2),
                Request::Shell(ShellRequest::CreateShellSurface {
                    queued_before: 0,
                    new_id: oid(5),
                    version: 1,
                    surface: oid(3),
                    role: ShellSurfaceRole::StatusBar,
                }),
                0,
                0,
            ),
            DispatchOutcome::Reply {
                event: Event::Reply {
                    status: ReplyStatus::Ok,
                    ..
                },
                ..
            }
        ));
        assert_eq!(
            quota_neg.handle_request(
                oid(2),
                Request::Shell(ShellRequest::CreateShellSurface {
                    queued_before: 0,
                    new_id: oid(6),
                    version: 1,
                    surface: oid(4),
                    role: ShellSurfaceRole::Overlay,
                }),
                0,
                0,
            ),
            DispatchOutcome::Reply {
                event: Event::Reply {
                    status: ReplyStatus::Error(CallError::QuotaExceeded),
                    detail: QuotaKind::Views.code(),
                },
                close_connection: false,
            }
        );
    }
}
