//! The 36 numbered conformance requirements of display protocol v0
//! (`1..=18` baseline core v1, `19..=30` compatible v2 and shell-v2 additions,
//! and `31..=36` reconnect and epoch rules).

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

/// Metadata for a single numbered protocol conformance requirement (`1..=36`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Requirement {
    /// 1-based requirement number (`1..=36`).
    pub number: u8,
    /// Protocol object interface that owns this requirement.
    pub object: InterfaceId,
    /// Which protocol peer(s) must pass this requirement.
    pub side: ConformanceSide,
    /// Short summary matching `docs/features/display/proto.md`.
    pub title: &'static str,
}

/// Number of baseline v1 conformance requirements (`1..=18`).
pub const BASE_REQUIREMENT_COUNT: usize = 18;

/// Total number of numbered conformance requirements in v0 (`1..=36`).
pub const REQUIREMENT_COUNT: usize = 36;

/// All 36 numbered conformance requirements (`1..=18` baseline core v1,
/// `19..=30` compatible v2 core and privileged shell-extension v2, and
/// `31..=36` reconnect and epoch requirements).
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
    Requirement {
        number: 19,
        object: InterfaceId::Session,
        side: ConformanceSide::Both,
        title: "Session v2 frame limit (8192 B vs v1 512 B) and reserved Session.Lost",
    },
    Requirement {
        number: 20,
        object: InterfaceId::Session,
        side: ConformanceSide::Server,
        title: "Reserved slots (7..=11, 17) omitted from Welcome and rejected with Unsupported on Bind",
    },
    Requirement {
        number: 21,
        object: InterfaceId::Popup,
        side: ConformanceSide::Both,
        title: "Popup anchored creation, Reposition/Configure/Dismissed, and Destroy RoleLost",
    },
    Requirement {
        number: 22,
        object: InterfaceId::Clipboard,
        side: ConformanceSide::Both,
        title: "Clipboard singleton eager snapshot SetSnapshot, ReadSnapshot, OfferAvailable, and Clear",
    },
    Requirement {
        number: 23,
        object: InterfaceId::Output,
        side: ConformanceSide::Both,
        title: "Output logical Geometry, ModeChanged, Removed, Done, and post-Destroy silence",
    },
    Requirement {
        number: 24,
        object: InterfaceId::FrameCredit,
        side: ConformanceSide::Both,
        title: "FrameCredit creation via Surface.RequestFrame or Bind, monotonic Credit, and Destroy",
    },
    Requirement {
        number: 25,
        object: InterfaceId::PresentationFeedback,
        side: ConformanceSide::Both,
        title: "PresentationFeedback one-shot Presented/Discarded delivery and object retirement",
    },
    Requirement {
        number: 26,
        object: InterfaceId::AppView,
        side: ConformanceSide::Both,
        title: "Session.CreateDialog (AppView v2), 20-byte Configure v2 with serial, and AckConfigure",
    },
    Requirement {
        number: 27,
        object: InterfaceId::Surface,
        side: ConformanceSide::Both,
        title: "Surface.Commit v2 and Keyboard.Key v2 trace field with strict v1/v2 frame lengths",
    },
    Requirement {
        number: 28,
        object: InterfaceId::Seat,
        side: ConformanceSide::Both,
        title: "Seat v2 Capabilities delivery with reserved-bit rejection and absence on Seat v1",
    },
    Requirement {
        number: 29,
        object: InterfaceId::Keyboard,
        side: ConformanceSide::Both,
        title: "Keyboard v2 NamedKey 10..=13 and v1 degradation preserving HidUsage",
    },
    Requirement {
        number: 30,
        object: InterfaceId::ShellManager,
        side: ConformanceSide::Both,
        title: "Privileged shell extension v2 messages, singleton shell role, and v2 layer policy",
    },
    Requirement {
        number: 31,
        object: InterfaceId::Session,
        side: ConformanceSide::Both,
        title: "Multi-session Session.Lost broadcast and client lost/closed reconnect handoff",
    },
    Requirement {
        number: 32,
        object: InterfaceId::Session,
        side: ConformanceSide::Both,
        title: "Reconnect Hello/Welcome strictly advancing epoch and non-regressing client next_id",
    },
    Requirement {
        number: 33,
        object: InterfaceId::Session,
        side: ConformanceSide::Both,
        title: "Post-reconnect old-epoch object handle rejection on client and server",
    },
    Requirement {
        number: 34,
        object: InterfaceId::Keyboard,
        side: ConformanceSide::Both,
        title: "Post-reconnect old-epoch keyboard event filtering and restarted FocusGen delivery",
    },
    Requirement {
        number: 35,
        object: InterfaceId::Session,
        side: ConformanceSide::Server,
        title: "Server epoch equality adoption without self-incrementing and zero restart leaks",
    },
    Requirement {
        number: 36,
        object: InterfaceId::ShellManager,
        side: ConformanceSide::Both,
        title: "Privileged shell session reconnect re-authentication and non-shell denial",
    },
];

/// Looks up a numbered requirement (`1..=36`).
pub fn requirement(number: u8) -> Option<&'static Requirement> {
    let idx = usize::from(number).checked_sub(1)?;
    REQUIREMENTS.get(idx)
}
