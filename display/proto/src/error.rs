//! Wire error model covering the 15 protocol error codes.
//!
//! Class A errors (`1..=6`) are returned synchronously via `Session.Reply` and
//! keep the session open (except `VersionMismatch`, which ends the connection
//! before a session is established). Class B errors (`64..=72`) are protocol
//! violations sent via `Session.Violation`, after which the server closes the
//! session. Transport-level outcomes (`QueueFull`, `Timeout`, `Disconnected`)
//! are non-wire results defined by the client transport layer and do not appear
//! here.

/// Class A synchronous call errors (`1..=6`), returned in `Session.Reply.status`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u16)]
pub enum CallError {
    /// `Hello` major version differs from the server's major version.
    VersionMismatch = 1,
    /// Interface or requested version is not supported/offered by the server.
    Unsupported = 2,
    /// Interface or operation is supported by the server but forbidden for the session role.
    PermissionDenied = 3,
    /// Session quota would be exceeded (`detail` carries [`QuotaKind`]).
    QuotaExceeded = 4,
    /// Well-formed arguments failed validation (e.g. invalid `BufferDesc`, format, or attachment).
    InvalidArgument = 5,
    /// Server could not allocate internal state for the call.
    OutOfMemory = 6,
}

impl CallError {
    /// All 6 Class A wire error codes in numeric order.
    pub const ALL: [CallError; 6] = [
        CallError::VersionMismatch,
        CallError::Unsupported,
        CallError::PermissionDenied,
        CallError::QuotaExceeded,
        CallError::InvalidArgument,
        CallError::OutOfMemory,
    ];

    /// Numeric wire code (`1..=6`).
    pub const fn code(self) -> u16 {
        self as u16
    }

    /// Decodes a Class A wire code (`1..=6`).
    pub const fn from_code(code: u16) -> Option<CallError> {
        match code {
            1 => Some(CallError::VersionMismatch),
            2 => Some(CallError::Unsupported),
            3 => Some(CallError::PermissionDenied),
            4 => Some(CallError::QuotaExceeded),
            5 => Some(CallError::InvalidArgument),
            6 => Some(CallError::OutOfMemory),
            _ => None,
        }
    }
}

/// Quota kind carried in `Session.Reply.detail` when `status == QuotaExceeded`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum QuotaKind {
    /// Surface count quota.
    Surfaces = 1,
    /// View count quota.
    Views = 2,
    /// Buffer count quota.
    Buffers = 3,
    /// Total buffer bytes quota (including private copies).
    BufferBytes = 4,
}

impl QuotaKind {
    /// Numeric wire code (`1..=4`).
    pub const fn code(self) -> u32 {
        self as u32
    }

    /// Decodes a quota kind code (`1..=4`).
    pub const fn from_code(code: u32) -> Option<QuotaKind> {
        match code {
            1 => Some(QuotaKind::Surfaces),
            2 => Some(QuotaKind::Views),
            3 => Some(QuotaKind::Buffers),
            4 => Some(QuotaKind::BufferBytes),
            _ => None,
        }
    }
}

/// Status field of `Session.Reply`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ReplyStatus {
    /// Call succeeded (`status = 0`).
    Ok,
    /// Call failed with a Class A error (`status = 1..=6`).
    Error(CallError),
}

impl ReplyStatus {
    /// Wire representation (`0` for `Ok`, `1..=6` for `Error`).
    pub const fn code(self) -> u16 {
        match self {
            ReplyStatus::Ok => 0,
            ReplyStatus::Error(err) => err.code(),
        }
    }

    /// Decodes a `Reply.status` wire value (`0..=6`), rejecting unknown codes.
    pub const fn from_code(code: u16) -> Result<ReplyStatus, ViolationReason> {
        if code == 0 {
            Ok(ReplyStatus::Ok)
        } else if let Some(err) = CallError::from_code(code) {
            Ok(ReplyStatus::Error(err))
        } else {
            Err(ViolationReason::OutOfRange)
        }
    }
}

/// Class B protocol violation codes (`64..=72`), carried in `Session.Violation.reason`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u16)]
pub enum ViolationReason {
    /// Frame is shorter than its header, stated length, or expected arguments/segments.
    Truncated = 64,
    /// Frame exceeds `MAX_FRAME`, has trailing bytes, or a segment count exceeds its bound.
    TooLong = 65,
    /// Value, enum code, reserved bit, alignment, padding, scalar, or required non-zero field is out of range.
    OutOfRange = 66,
    /// Opcode is not defined for the target object's interface and version.
    UnknownOperation = 67,
    /// Target or referenced object identifier is not a live object of the session.
    UnknownObject = 68,
    /// Referenced identifier is a live object of a different interface than required.
    WrongKind = 69,
    /// Client `new_id` is outside `[2, 2^31)` or not strictly greater than previously used IDs.
    BadNewId = 70,
    /// Request violates the object's state machine or `queued_before` ordering.
    StateViolation = 71,
    /// Server faulted while copying from a client buffer on latch.
    BufferFault = 72,
}

impl ViolationReason {
    /// All 9 Class B wire error codes in numeric order.
    pub const ALL: [ViolationReason; 9] = [
        ViolationReason::Truncated,
        ViolationReason::TooLong,
        ViolationReason::OutOfRange,
        ViolationReason::UnknownOperation,
        ViolationReason::UnknownObject,
        ViolationReason::WrongKind,
        ViolationReason::BadNewId,
        ViolationReason::StateViolation,
        ViolationReason::BufferFault,
    ];

    /// Numeric wire code (`64..=72`).
    pub const fn code(self) -> u16 {
        self as u16
    }

    /// Decodes a Class B wire code (`64..=72`).
    pub const fn from_code(code: u16) -> Option<ViolationReason> {
        match code {
            64 => Some(ViolationReason::Truncated),
            65 => Some(ViolationReason::TooLong),
            66 => Some(ViolationReason::OutOfRange),
            67 => Some(ViolationReason::UnknownOperation),
            68 => Some(ViolationReason::UnknownObject),
            69 => Some(ViolationReason::WrongKind),
            70 => Some(ViolationReason::BadNewId),
            71 => Some(ViolationReason::StateViolation),
            72 => Some(ViolationReason::BufferFault),
            _ => None,
        }
    }
}

/// Complete set of 15 wire error codes across Class A and Class B.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WireErrorCode {
    /// Class A synchronous call error (`1..=6`).
    ClassA(CallError),
    /// Class B protocol violation (`64..=72`).
    ClassB(ViolationReason),
}

impl WireErrorCode {
    /// Every wire error code defined by v0 (`6 + 9 = 15`).
    pub const ALL: [WireErrorCode; 15] = [
        WireErrorCode::ClassA(CallError::VersionMismatch),
        WireErrorCode::ClassA(CallError::Unsupported),
        WireErrorCode::ClassA(CallError::PermissionDenied),
        WireErrorCode::ClassA(CallError::QuotaExceeded),
        WireErrorCode::ClassA(CallError::InvalidArgument),
        WireErrorCode::ClassA(CallError::OutOfMemory),
        WireErrorCode::ClassB(ViolationReason::Truncated),
        WireErrorCode::ClassB(ViolationReason::TooLong),
        WireErrorCode::ClassB(ViolationReason::OutOfRange),
        WireErrorCode::ClassB(ViolationReason::UnknownOperation),
        WireErrorCode::ClassB(ViolationReason::UnknownObject),
        WireErrorCode::ClassB(ViolationReason::WrongKind),
        WireErrorCode::ClassB(ViolationReason::BadNewId),
        WireErrorCode::ClassB(ViolationReason::StateViolation),
        WireErrorCode::ClassB(ViolationReason::BufferFault),
    ];

    /// Numeric wire code.
    pub const fn code(self) -> u16 {
        match self {
            WireErrorCode::ClassA(err) => err.code(),
            WireErrorCode::ClassB(err) => err.code(),
        }
    }

    /// Decodes any of the 15 wire error codes.
    pub const fn from_code(code: u16) -> Option<WireErrorCode> {
        if let Some(err) = CallError::from_code(code) {
            Some(WireErrorCode::ClassA(err))
        } else if let Some(err) = ViolationReason::from_code(code) {
            Some(WireErrorCode::ClassB(err))
        } else {
            None
        }
    }
}

/// Error returned when encoding a frame into a caller-provided slice.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EncodeError {
    /// Destination buffer is smaller than the encoded frame.
    BufferTooSmall,
    /// Encoded frame would exceed `MAX_FRAME` or a segment count exceeds its bound.
    TooLong,
    /// A message field violates wire invariants (for example `synthetic` without `Release`).
    InvalidField(ViolationReason),
}
