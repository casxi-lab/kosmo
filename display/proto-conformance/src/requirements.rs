//! The 18 numbered conformance requirements of display protocol v0.

use kosmo_proto::InterfaceId;

/// Which side(s) a conformance requirement applies to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ConformanceSide {
    /// Checked against the server state machine.
    Server,
    /// Checked against the client state machine.
    Client,
    /// Checked against both server and client state machines.
    Both,
}

impl ConformanceSide {
    /// Whether this requirement has a server-side check.
    pub const fn includes_server(self) -> bool {
        matches!(self, ConformanceSide::Server | ConformanceSide::Both)
    }

    /// Whether this requirement has a client-side check.
    pub const fn includes_client(self) -> bool {
        matches!(self, ConformanceSide::Client | ConformanceSide::Both)
    }
}

/// Metadata for a single numbered protocol conformance requirement (`1..=18`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Requirement {
    /// 1-based requirement number (`1..=18`).
    pub number: u8,
    /// Core protocol object interface that owns this requirement.
    pub object: InterfaceId,
    /// Which protocol peer(s) must pass this requirement.
    pub side: ConformanceSide,
    /// Short summary matching `docs/features/display/proto.md`.
    pub title: &'static str,
}

/// Total number of numbered conformance requirements in v0.
pub const REQUIREMENT_COUNT: usize = 18;

/// All 18 numbered conformance requirements grouped by the 6 core objects
/// (`Session` 5, `Buffer` 3, `Surface` 3, `AppView` 2, `Seat` 2, `Keyboard` 3).
pub const REQUIREMENTS: &[Requirement] = &[
    Requirement {
        number: 1,
        object: InterfaceId::Session,
        side: ConformanceSide::Both,
        title: "Handshake major check, Welcome negotiation, and role-filtered interfaces",
    },
    Requirement {
        number: 2,
        object: InterfaceId::Session,
        side: ConformanceSide::Both,
        title: "Session lifecycle state machine and Bind version/role negotiation",
    },
    Requirement {
        number: 3,
        object: InterfaceId::Session,
        side: ConformanceSide::Both,
        title: "Monotonic object IDs, target/kind validation, and queued_before ordering",
    },
    Requirement {
        number: 4,
        object: InterfaceId::Session,
        side: ConformanceSide::Both,
        title: "Session Ping/Pong liveness probing with strictly increasing serials",
    },
    Requirement {
        number: 5,
        object: InterfaceId::Session,
        side: ConformanceSide::Both,
        title: "Session close cleanup and non-CreateBuffer memory-object guard",
    },
    Requirement {
        number: 6,
        object: InterfaceId::Buffer,
        side: ConformanceSide::Server,
        title: "CreateBuffer descriptor, format, memory-object, and quota validation",
    },
    Requirement {
        number: 7,
        object: InterfaceId::Buffer,
        side: ConformanceSide::Both,
        title: "Buffer Writable -> Committed -> Released -> Writable lifecycle and read-cursor gating",
    },
    Requirement {
        number: 8,
        object: InterfaceId::Buffer,
        side: ConformanceSide::Server,
        title: "Latch copy BufferFault violation and Writable-only Buffer.Destroy refund",
    },
    Requirement {
        number: 9,
        object: InterfaceId::Surface,
        side: ConformanceSide::Server,
        title: "One-way surface role lifecycle NoRole -> AppView -> RoleLost",
    },
    Requirement {
        number: 10,
        object: InterfaceId::Surface,
        side: ConformanceSide::Both,
        title: "Surface.Commit sequence ordering, bounded damage, and unread superseding",
    },
    Requirement {
        number: 11,
        object: InterfaceId::Surface,
        side: ConformanceSide::Server,
        title: "Surface.Destroy valid in any state with cascade and pending buffer releases",
    },
    Requirement {
        number: 12,
        object: InterfaceId::AppView,
        side: ConformanceSide::Both,
        title: "CreateAppView role check, view/private-copy quotas, and Configure before Reply",
    },
    Requirement {
        number: 13,
        object: InterfaceId::AppView,
        side: ConformanceSide::Both,
        title: "AppView.Destroy RoleLost transition, quota refund, and non-fatal size mismatch",
    },
    Requirement {
        number: 14,
        object: InterfaceId::Seat,
        side: ConformanceSide::Both,
        title: "At most one Seat per session and one Keyboard per Seat",
    },
    Requirement {
        number: 15,
        object: InterfaceId::Seat,
        side: ConformanceSide::Server,
        title: "Seat.Destroy cascades to Keyboard and stops keyboard events",
    },
    Requirement {
        number: 16,
        object: InterfaceId::Keyboard,
        side: ConformanceSide::Both,
        title: "Focus transition order (synthetic releases, Leave, Enter) and Key fields",
    },
    Requirement {
        number: 17,
        object: InterfaceId::Keyboard,
        side: ConformanceSide::Client,
        title: "Client epoch/object filtering, Keyboard.Destroy silence, and immediate Enter",
    },
    Requirement {
        number: 18,
        object: InterfaceId::Keyboard,
        side: ConformanceSide::Both,
        title: "Ordinary event queue overflow (C_E = 64), reserved Overflow, and recovery",
    },
];

/// Looks up a numbered requirement (`1..=18`).
pub fn requirement(number: u8) -> Option<&'static Requirement> {
    let idx = usize::from(number).checked_sub(1)?;
    REQUIREMENTS.get(idx)
}
