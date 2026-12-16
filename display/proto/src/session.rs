//! Session object table and per-object version negotiation helpers.
//!
//! Every session tracks live objects with their pinned interface and version
//! (set once when the object is created or bound and immutable for its lifetime).
//! Multiple live objects of the same interface may exist simultaneously at
//! different versions.

use kosmo_types::{BufferDesc, Epoch};

use crate::bounds::{MAX_SESSION_OBJECTS, PROTOCOL_MAJOR, frame_limit};
use crate::codec::validate_create_buffer_desc;
use crate::error::{CallError, QuotaKind, ReplyStatus, ViolationReason};
use crate::messages::{Event, Request};
use crate::shell_ext::{
    SHELL_MANAGER_V2_VERSION, SHELL_MANAGER_VERSION, SHELL_SURFACE_V2_VERSION,
    SHELL_SURFACE_VERSION, ShellLayer, ShellRequest,
};
use crate::types::{FormatSet, InterfaceId, InterfaceList, InterfaceOffer, ObjectId};

/// An entry in a session's live object table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ObjectEntry {
    /// Non-zero object identifier.
    pub id: ObjectId,
    /// Interface kind of the object.
    pub interface: InterfaceId,
    /// Negotiated object version pinned at creation time (`>= 1`).
    pub version: u32,
}

const UNUSED_SLOT: Option<ObjectEntry> = None;

/// Fixed-capacity stack-allocated object table (`MAX_SESSION_OBJECTS = 32`) mapping live object
/// IDs to `(InterfaceId, version)`.
///
/// `last_client_id` advances only when a new client object is successfully allocated into the
/// table; a rejected call that does not insert an object does not consume or advance `last_client_id`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ObjectTable {
    entries: [Option<ObjectEntry>; MAX_SESSION_OBJECTS],
    last_client_id: u32,
}

impl ObjectTable {
    /// Creates an object table containing only `Session` (`1`) at `session_version` (`>= 1`).
    pub fn with_session(session_version: u32) -> Result<ObjectTable, ViolationReason> {
        if session_version == 0 {
            return Err(ViolationReason::OutOfRange);
        }
        let mut entries = [UNUSED_SLOT; MAX_SESSION_OBJECTS];
        entries[0] = Some(ObjectEntry {
            id: ObjectId::SESSION,
            interface: InterfaceId::Session,
            version: session_version,
        });
        Ok(ObjectTable {
            entries,
            last_client_id: ObjectId::SESSION.get(),
        })
    }

    /// Creates a pre-handshake table with `Session` (`1`) at placeholder version `1` for `Hello`.
    pub const fn new_connected() -> ObjectTable {
        let mut entries = [UNUSED_SLOT; MAX_SESSION_OBJECTS];
        entries[0] = Some(ObjectEntry {
            id: ObjectId::SESSION,
            interface: InterfaceId::Session,
            version: 1,
        });
        ObjectTable {
            entries,
            last_client_id: 1,
        }
    }

    /// Looks up `(InterfaceId, version)` for a live object.
    pub fn get(&self, id: ObjectId) -> Option<(InterfaceId, u32)> {
        self.entries
            .iter()
            .flatten()
            .find(|entry| entry.id == id)
            .map(|entry| (entry.interface, entry.version))
    }

    /// Looks up a live object expected to implement `expected`, distinguishing
    /// [`ViolationReason::UnknownObject`] (`68`) and [`ViolationReason::WrongKind`] (`69`).
    pub fn get_kind(&self, id: ObjectId, expected: InterfaceId) -> Result<u32, ViolationReason> {
        let (iface, version) = self.get(id).ok_or(ViolationReason::UnknownObject)?;
        if iface != expected {
            return Err(ViolationReason::WrongKind);
        }
        Ok(version)
    }

    /// Updates the pinned version of `Session` (`1`) once `Welcome` is negotiated.
    pub fn set_session_version(&mut self, version: u32) -> Result<(), ViolationReason> {
        if version == 0 {
            return Err(ViolationReason::OutOfRange);
        }
        for slot in &mut self.entries {
            if let Some(entry) = slot
                && entry.id == ObjectId::SESSION
            {
                entry.version = version;
                return Ok(());
            }
        }
        Err(ViolationReason::UnknownObject)
    }

    /// Inserts a newly created client object in `[2, 2^31)` with strictly increasing ID.
    pub fn insert_client(
        &mut self,
        new_id: ObjectId,
        interface: InterfaceId,
        version: u32,
    ) -> Result<(), ViolationReason> {
        if version == 0 {
            return Err(ViolationReason::OutOfRange);
        }
        if !new_id.is_client_range() || new_id.get() <= self.last_client_id {
            return Err(ViolationReason::BadNewId);
        }
        for slot in &mut self.entries {
            if slot.is_none() {
                *slot = Some(ObjectEntry {
                    id: new_id,
                    interface,
                    version,
                });
                self.last_client_id = new_id.get();
                return Ok(());
            }
        }
        Err(ViolationReason::StateViolation)
    }

    /// Removes a live object (used on `Destroy`). Returns `false` if absent.
    pub fn remove(&mut self, id: ObjectId) -> bool {
        for slot in &mut self.entries {
            if let Some(entry) = slot
                && entry.id == id
            {
                *slot = None;
                return true;
            }
        }
        false
    }

    /// Number of live objects currently in the table.
    pub fn len(&self) -> usize {
        self.entries.iter().flatten().count()
    }

    /// Whether no objects are live.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Highest client-created object ID accepted so far.
    pub const fn last_client_id(&self) -> u32 {
        self.last_client_id
    }

    /// Negotiated version of the `Session` object (`1` if absent).
    pub fn session_version(&self) -> u32 {
        self.get(ObjectId::SESSION).map_or(1, |(_, ver)| ver)
    }

    /// Effective wire frame byte limit for this session (`MAX_FRAME` on v1, `MAX_FRAME_V2` on v2+).
    pub fn max_frame_size(&self) -> usize {
        frame_limit(self.session_version())
    }
}

/// Computes the client's chosen object version (`min(client_max, welcome_listed_max)`),
/// returning `None` if either version is `0`.
pub const fn negotiate_client_version(client_max: u32, welcome_listed_max: u32) -> Option<u32> {
    if client_max == 0 || welcome_listed_max == 0 {
        None
    } else if client_max < welcome_listed_max {
        Some(client_max)
    } else {
        Some(welcome_listed_max)
    }
}

/// Session capabilities / roles assigned by the trusted side from peer identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionRole {
    /// Whether the session may create application views (`CreateAppView`).
    pub application: bool,
    /// Whether the session may bind privileged shell-extension interfaces (`0x0100..=0x01FF`).
    pub shell: bool,
}

impl SessionRole {
    /// Standard unprivileged application role.
    pub const APPLICATION: SessionRole = SessionRole {
        application: true,
        shell: false,
    };

    /// Shell role without application-view creation permission.
    pub const SHELL: SessionRole = SessionRole {
        application: false,
        shell: true,
    };

    /// Restricted role with neither application nor shell privileges.
    pub const RESTRICTED: SessionRole = SessionRole {
        application: false,
        shell: false,
    };
}

/// Resource limits for a session.
///
/// Note that [`SessionNegotiator`] stores live surfaces and buffers in fixed `[Option<...>; 32]`
/// backing arrays (and [`ObjectTable`] holds up to `MAX_SESSION_OBJECTS = 32` live objects), so
/// exceeding 32 live surfaces or buffers under custom quotas returns [`CallError::OutOfMemory`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionQuotas {
    pub max_surfaces: u32,
    pub max_views: u32,
    pub max_buffers: u32,
    pub max_buffer_bytes: u64,
}

impl Default for SessionQuotas {
    fn default() -> SessionQuotas {
        SessionQuotas {
            max_surfaces: 16,
            max_views: 8,
            max_buffers: 32,
            max_buffer_bytes: 64 * 1024 * 1024,
        }
    }
}

/// Server-side protocol configuration for handshake and version negotiation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ServerConfig {
    /// Display server epoch.
    pub epoch: Epoch,
    /// Accepted pixel formats advertised in `Welcome.formats`.
    pub formats: FormatSet,
    /// Output width advertised in `Welcome`.
    pub output_width: u32,
    /// Output height advertised in `Welcome`.
    pub output_height: u32,
    /// Highest `Session` version supported by the server (`>= 1`).
    pub max_session_version: u32,
    /// Highest version supported by the server for each core interface `1..=6`.
    pub max_versions: [u32; 6],
    /// Highest version supported by the server for active v2 core interfaces `12..=16`
    /// (`[Popup, Clipboard, Output, FrameCredit, PresentationFeedback]`; `0` means unoffered).
    pub max_v2_versions: [u32; 5],
    /// Whether the server implements the shell extension (`0x0100..=0x01FF`) for shell roles.
    pub supports_shell_extension: bool,
    /// Highest version of `ShellManager` (`0x0100`) offered when shell extensions are enabled.
    pub max_shell_manager_version: u32,
    /// Highest version of `ShellSurface` (`0x0101`) offered when shell extensions are enabled.
    pub max_shell_surface_version: u32,
    /// Session quotas.
    pub quotas: SessionQuotas,
}

impl ServerConfig {
    /// Default v1 server configuration (core `1..=6` at version 1, `12..=16` unoffered).
    pub const fn v0_default(epoch: Epoch) -> ServerConfig {
        ServerConfig {
            epoch,
            formats: FormatSet::ALL,
            output_width: 800,
            output_height: 480,
            max_session_version: 1,
            max_versions: [1; 6],
            max_v2_versions: [0; 5],
            supports_shell_extension: true,
            max_shell_manager_version: SHELL_MANAGER_VERSION,
            max_shell_surface_version: SHELL_SURFACE_VERSION,
            quotas: SessionQuotas {
                max_surfaces: 16,
                max_views: 8,
                max_buffers: 32,
                max_buffer_bytes: 64 * 1024 * 1024,
            },
        }
    }

    /// Extended v2 server configuration (`Session`/`Surface`/`AppView`/`Seat`/`Keyboard` at v2,
    /// `Buffer` at v1, active core `12..=16` at v1, reserved `7..=11` and `17` unoffered,
    /// shell extensions at v2).
    pub const fn v0_v2(epoch: Epoch) -> ServerConfig {
        ServerConfig {
            epoch,
            formats: FormatSet::ALL,
            output_width: 800,
            output_height: 480,
            max_session_version: 2,
            max_versions: [2, 1, 2, 2, 2, 2],
            max_v2_versions: [1; 5],
            supports_shell_extension: true,
            max_shell_manager_version: SHELL_MANAGER_V2_VERSION,
            max_shell_surface_version: SHELL_SURFACE_V2_VERSION,
            quotas: SessionQuotas {
                max_surfaces: 16,
                max_views: 8,
                max_buffers: 32,
                max_buffer_bytes: 64 * 1024 * 1024,
            },
        }
    }

    /// Maximum version for any v0 interface (`0` when unoffered or reserved).
    pub const fn max_version(&self, interface: InterfaceId) -> u32 {
        match interface {
            InterfaceId::Session => self.max_session_version,
            InterfaceId::Buffer => self.max_versions[1],
            InterfaceId::Surface => self.max_versions[2],
            InterfaceId::AppView => self.max_versions[3],
            InterfaceId::Seat => self.max_versions[4],
            InterfaceId::Keyboard => self.max_versions[5],
            InterfaceId::Popup => self.max_v2_versions[0],
            InterfaceId::Clipboard => self.max_v2_versions[1],
            InterfaceId::Output => self.max_v2_versions[2],
            InterfaceId::FrameCredit => self.max_v2_versions[3],
            InterfaceId::PresentationFeedback => self.max_v2_versions[4],
            InterfaceId::EmbeddedView
            | InterfaceId::Pointer
            | InterfaceId::Touch
            | InterfaceId::TextInput
            | InterfaceId::ImeSession
            | InterfaceId::Capture => 0,
            InterfaceId::ShellManager => {
                if self.supports_shell_extension {
                    self.max_shell_manager_version
                } else {
                    0
                }
            }
            InterfaceId::ShellSurface => {
                if self.supports_shell_extension {
                    self.max_shell_surface_version
                } else {
                    0
                }
            }
        }
    }

    /// Builds the core `Welcome.interfaces` list offered for `session_version`.
    ///
    /// Sessions negotiated below version 2 emit only baseline core interfaces `1..=6`
    /// (with `Session` capped at `session_version`) so v1 peers never see unknown
    /// interface IDs `12..=16`. Reserved slots (`7..=11` and `17`) and extension
    /// ranges never appear here.
    pub fn welcome_interfaces(
        &self,
        session_version: u32,
    ) -> Result<InterfaceList, ViolationReason> {
        let mut list = InterfaceList::new();
        let core: &[InterfaceId] = if session_version < 2 {
            &InterfaceId::ALL
        } else {
            &InterfaceId::ACTIVE_CORE_V2
        };
        for &iface in core {
            let mut ver = self.max_version(iface);
            if session_version < 2 && iface == InterfaceId::Session {
                ver = ver.min(session_version);
            }
            if ver > 0 {
                list.push(InterfaceOffer::new(iface, ver)?)?;
            }
        }
        Ok(list)
    }

    /// Builds the `Welcome.interfaces` list filtered for `role` and `session_version`.
    ///
    /// Sessions carrying `role.shell == true` also receive `ShellManager` (`0x0100`)
    /// when `self.supports_shell_extension` is enabled.
    pub fn welcome_interfaces_for(
        &self,
        role: SessionRole,
        session_version: u32,
    ) -> Result<InterfaceList, ViolationReason> {
        let mut list = self.welcome_interfaces(session_version)?;
        if self.supports_shell_extension && role.shell && self.max_shell_manager_version > 0 {
            list.push(InterfaceOffer::new(
                InterfaceId::ShellManager,
                self.max_shell_manager_version,
            )?)?;
        }
        Ok(list)
    }
}

/// Lifecycle phase of a protocol session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionPhase {
    /// Connection opened; waiting for `Session.Hello`.
    Connected,
    /// `Hello` succeeded and `Welcome` was sent.
    Established,
    /// Session closed (either `VersionMismatch` on `Hello` or Class B `Violation`).
    Closed,
}

/// Outcome of handling a single client request in [`SessionNegotiator`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DispatchOutcome {
    /// Handshake succeeded; send `Welcome` and keep session established.
    Welcome(Event),
    /// Synchronous call produced a `Reply` (`Ok` or Class A error); session closes on `VersionMismatch`.
    Reply {
        event: Event,
        close_connection: bool,
    },
    /// Queued request accepted with no reply.
    Accepted,
    /// Protocol violation; send `Violation` and close the session.
    Violation(Event),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SurfaceRoleState {
    NoRole,
    AppView(ObjectId),
    ShellSurface(ObjectId),
    Popup(ObjectId),
    RoleLost,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SurfaceTrack {
    id: ObjectId,
    role: SurfaceRoleState,
    last_seq: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct BufferTrack {
    id: ObjectId,
    bytes: u64,
    committed: bool,
}

const UNUSED_SURFACE: Option<SurfaceTrack> = None;
const UNUSED_BUFFER: Option<BufferTrack> = None;

/// Per-session protocol negotiation and object-state validator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionNegotiator {
    config: ServerConfig,
    role: SessionRole,
    phase: SessionPhase,
    table: ObjectTable,
    negotiated_session_version: Option<u32>,
    queued_count: u64,
    seat: Option<ObjectId>,
    keyboard: Option<ObjectId>,
    clipboard: Option<ObjectId>,
    shell_manager: Option<ObjectId>,
    surfaces: [Option<SurfaceTrack>; 32],
    buffers: [Option<BufferTrack>; 32],
    views_count: u32,
    buffer_bytes_used: u64,
    force_oom: bool,
}

impl SessionNegotiator {
    /// Starts a new connection in [`SessionPhase::Connected`].
    pub const fn new(config: ServerConfig, role: SessionRole) -> SessionNegotiator {
        SessionNegotiator {
            config,
            role,
            phase: SessionPhase::Connected,
            table: ObjectTable::new_connected(),
            negotiated_session_version: None,
            queued_count: 0,
            seat: None,
            keyboard: None,
            clipboard: None,
            shell_manager: None,
            surfaces: [UNUSED_SURFACE; 32],
            buffers: [UNUSED_BUFFER; 32],
            views_count: 0,
            buffer_bytes_used: 0,
            force_oom: false,
        }
    }

    /// Current session lifecycle phase.
    pub const fn phase(&self) -> SessionPhase {
        self.phase
    }

    /// Negotiated `Session` version once `Established`.
    pub const fn session_version(&self) -> Option<u32> {
        self.negotiated_session_version
    }

    /// Live object table for decoding frames and inspecting pinned per-object versions.
    pub const fn object_table(&self) -> &ObjectTable {
        &self.table
    }

    /// Removes a server-retired one-shot object (such as a delivered `PresentationFeedback`)
    /// from the live object table without altering wire semantics or `last_client_id`.
    pub fn retire_server_object(&mut self, id: ObjectId, expected: InterfaceId) -> bool {
        if self.table.get_kind(id, expected).is_ok() {
            self.table.remove(id)
        } else {
            false
        }
    }

    /// Forces the next state-allocating call to return [`CallError::OutOfMemory`].
    pub fn set_force_oom(&mut self, force: bool) {
        self.force_oom = force;
    }

    fn violation(&mut self, reason: ViolationReason, opcode: u16, object: u32) -> DispatchOutcome {
        self.phase = SessionPhase::Closed;
        DispatchOutcome::Violation(Event::Violation {
            reason,
            opcode,
            object,
        })
    }

    fn reply_err(
        &mut self,
        err: CallError,
        detail: u32,
        close_connection: bool,
    ) -> DispatchOutcome {
        if close_connection {
            self.phase = SessionPhase::Closed;
        }
        DispatchOutcome::Reply {
            event: Event::Reply {
                status: ReplyStatus::Error(err),
                detail,
            },
            close_connection,
        }
    }

    fn reply_ok(&self) -> DispatchOutcome {
        DispatchOutcome::Reply {
            event: Event::Reply {
                status: ReplyStatus::Ok,
                detail: 0,
            },
            close_connection: false,
        }
    }

    /// Decodes a raw request frame against the live object table and dispatches it.
    pub fn handle_raw_request(
        &mut self,
        bytes: &[u8],
        attached_memory_objects: usize,
        attached_memory_bytes: usize,
    ) -> DispatchOutcome {
        let decoded = match crate::codec::decode_request(bytes, &self.table) {
            Ok(decoded) => decoded,
            Err(reason) => {
                let (obj, op) = peek_header_fields(bytes);
                return self.violation(reason, op, obj);
            }
        };
        self.handle_request(
            decoded.object,
            decoded.request,
            attached_memory_objects,
            attached_memory_bytes,
        )
    }

    /// Dispatches a decoded request against session negotiation, attachment, quota,
    /// and object-lifecycle rules.
    pub fn handle_request(
        &mut self,
        target: ObjectId,
        request: Request,
        attached_memory_objects: usize,
        attached_memory_bytes: usize,
    ) -> DispatchOutcome {
        let opcode = request.opcode();
        if self.phase == SessionPhase::Closed {
            return self.violation(ViolationReason::StateViolation, opcode, target.get());
        }
        let pinned_version = match self.table.get_kind(target, request.interface()) {
            Ok(ver) => ver,
            Err(reason) => return self.violation(reason, opcode, target.get()),
        };
        if pinned_version < request.min_version() {
            return self.violation(ViolationReason::UnknownOperation, opcode, target.get());
        }

        match self.phase {
            SessionPhase::Connected => {
                let Request::Hello {
                    queued_before,
                    major,
                    session_version,
                } = request
                else {
                    return self.violation(ViolationReason::StateViolation, opcode, target.get());
                };
                if queued_before != 0 {
                    return self.violation(ViolationReason::StateViolation, opcode, target.get());
                }
                if major != PROTOCOL_MAJOR {
                    return self.reply_err(
                        CallError::VersionMismatch,
                        u32::from(PROTOCOL_MAJOR),
                        true,
                    );
                }
                if let Err(err) = request.validate_memory_objects(attached_memory_objects) {
                    return self.reply_err(err, 0, false);
                }
                let Some(negotiated) =
                    negotiate_client_version(session_version, self.config.max_session_version)
                else {
                    return self.violation(ViolationReason::OutOfRange, opcode, target.get());
                };
                let Ok(interfaces) = self.config.welcome_interfaces_for(self.role, negotiated)
                else {
                    return self.violation(ViolationReason::StateViolation, opcode, target.get());
                };
                if self.table.set_session_version(negotiated).is_err() {
                    return self.violation(ViolationReason::StateViolation, opcode, target.get());
                }
                self.negotiated_session_version = Some(negotiated);
                self.phase = SessionPhase::Established;
                DispatchOutcome::Welcome(Event::Welcome {
                    epoch: self.config.epoch,
                    formats: self.config.formats,
                    output_width: self.config.output_width,
                    output_height: self.config.output_height,
                    session_version: negotiated,
                    interfaces,
                })
            }
            SessionPhase::Established => {
                if matches!(request, Request::Hello { .. }) {
                    return self.violation(ViolationReason::StateViolation, opcode, target.get());
                }
                if request.is_call() {
                    if let Err(err) = request.validate_memory_objects(attached_memory_objects) {
                        return self.reply_err(err, 0, false);
                    }
                } else if attached_memory_objects != 0 {
                    return self.violation(ViolationReason::StateViolation, opcode, target.get());
                } else {
                    self.queued_count = self.queued_count.saturating_add(1);
                }
                match request {
                    Request::Hello { .. } => {
                        self.violation(ViolationReason::StateViolation, opcode, target.get())
                    }
                    Request::Bind {
                        queued_before,
                        interface,
                        version,
                        new_id,
                    } => {
                        self.handle_bind(target, opcode, queued_before, interface, version, new_id)
                    }
                    Request::CreateBuffer {
                        queued_before,
                        new_id,
                        version,
                        width,
                        height,
                        stride,
                        format,
                    } => self.handle_create_buffer(
                        target,
                        opcode,
                        queued_before,
                        new_id,
                        version,
                        width,
                        height,
                        stride,
                        format,
                        attached_memory_bytes,
                    ),
                    Request::CreateSurface {
                        queued_before,
                        new_id,
                        version,
                    } => self.handle_create_surface(target, opcode, queued_before, new_id, version),
                    Request::CreateAppView {
                        queued_before,
                        new_id,
                        version,
                        surface,
                    } => self.handle_create_app_view(
                        target,
                        opcode,
                        queued_before,
                        new_id,
                        version,
                        surface,
                    ),
                    Request::Pong { .. } => DispatchOutcome::Accepted,
                    Request::CreatePopup {
                        queued_before,
                        new_id,
                        version,
                        surface,
                        parent,
                        anchor_width,
                        anchor_height,
                        width,
                        height,
                        ..
                    } => self.handle_create_popup(
                        target,
                        opcode,
                        queued_before,
                        new_id,
                        version,
                        surface,
                        parent,
                        anchor_width,
                        anchor_height,
                        width,
                        height,
                    ),
                    Request::CreateDialog {
                        queued_before,
                        new_id,
                        version,
                        surface,
                        ..
                    } => self.handle_create_dialog(
                        target,
                        opcode,
                        queued_before,
                        new_id,
                        version,
                        surface,
                    ),
                    Request::BufferDestroy => self.handle_buffer_destroy(target, opcode),
                    Request::SurfaceCommit {
                        seq,
                        buffer,
                        damage: _,
                    }
                    | Request::SurfaceCommitV2 {
                        seq,
                        buffer,
                        damage: _,
                        trace: _,
                    } => self.handle_surface_commit(target, opcode, seq, buffer),
                    Request::SurfaceDestroy => self.handle_surface_destroy(target),
                    Request::SurfaceRequestFrame {
                        queued_before,
                        new_id,
                        version,
                    } => self.handle_surface_create_child(
                        target,
                        opcode,
                        queued_before,
                        new_id,
                        version,
                        InterfaceId::FrameCredit,
                    ),
                    Request::SurfaceRequestFeedback {
                        queued_before,
                        new_id,
                        version,
                        ..
                    } => self.handle_surface_create_child(
                        target,
                        opcode,
                        queued_before,
                        new_id,
                        version,
                        InterfaceId::PresentationFeedback,
                    ),
                    Request::AppViewDestroy => self.handle_app_view_destroy(target),
                    Request::AppViewAckConfigure { .. } => DispatchOutcome::Accepted,
                    Request::SeatGetKeyboard {
                        queued_before,
                        new_id,
                        version,
                    } => self.handle_get_keyboard(target, opcode, queued_before, new_id, version),
                    Request::SeatDestroy => {
                        if let Some(kb) = self.keyboard.take() {
                            self.table.remove(kb);
                        }
                        self.seat = None;
                        self.table.remove(target);
                        DispatchOutcome::Accepted
                    }
                    Request::KeyboardDestroy => {
                        self.keyboard = None;
                        self.table.remove(target);
                        DispatchOutcome::Accepted
                    }
                    Request::PopupReposition {
                        queued_before,
                        anchor_width,
                        anchor_height,
                        width,
                        height,
                        ..
                    } => {
                        if queued_before != self.queued_count {
                            return self.violation(
                                ViolationReason::StateViolation,
                                opcode,
                                target.get(),
                            );
                        }
                        if anchor_width == 0 || anchor_height == 0 || width == 0 || height == 0 {
                            return self.reply_err(CallError::InvalidArgument, 0, false);
                        }
                        self.reply_ok()
                    }
                    Request::PopupDestroy => self.handle_popup_destroy(target),
                    Request::ClipboardSetSnapshot {
                        queued_before,
                        focus_surface,
                        ..
                    }
                    | Request::ClipboardReadSnapshot {
                        queued_before,
                        focus_surface,
                        ..
                    } => {
                        if queued_before != self.queued_count {
                            return self.violation(
                                ViolationReason::StateViolation,
                                opcode,
                                target.get(),
                            );
                        }
                        if let Err(reason) =
                            self.table.get_kind(focus_surface, InterfaceId::Surface)
                        {
                            return self.violation(reason, opcode, target.get());
                        }
                        self.reply_ok()
                    }
                    Request::ClipboardClear { queued_before } => {
                        if queued_before != self.queued_count {
                            return self.violation(
                                ViolationReason::StateViolation,
                                opcode,
                                target.get(),
                            );
                        }
                        self.reply_ok()
                    }
                    Request::ClipboardDestroy => {
                        self.clipboard = None;
                        self.table.remove(target);
                        DispatchOutcome::Accepted
                    }
                    Request::OutputDestroy
                    | Request::FrameCreditDestroy
                    | Request::PresentationFeedbackDestroy => {
                        self.table.remove(target);
                        DispatchOutcome::Accepted
                    }
                    Request::Shell(shell_req) => {
                        self.handle_shell_request(target, opcode, shell_req)
                    }
                    Request::Reserved(_) => {
                        self.violation(ViolationReason::UnknownOperation, opcode, target.get())
                    }
                }
            }
            SessionPhase::Closed => {
                self.violation(ViolationReason::StateViolation, opcode, target.get())
            }
        }
    }

    fn check_call_common(
        &self,
        queued_before: u64,
        new_id: ObjectId,
        version: u32,
    ) -> Result<(), ViolationReason> {
        if queued_before != self.queued_count {
            return Err(ViolationReason::StateViolation);
        }
        if version == 0 {
            return Err(ViolationReason::OutOfRange);
        }
        if !new_id.is_client_range() || new_id.get() <= self.table.last_client_id() {
            return Err(ViolationReason::BadNewId);
        }
        Ok(())
    }

    fn offered_version(&self, iface: InterfaceId) -> u32 {
        if self.table.session_version() < 2 && InterfaceId::V2_NEW_CORE.contains(&iface) {
            0
        } else {
            self.config.max_version(iface)
        }
    }

    fn check_shell_call(
        &mut self,
        target: ObjectId,
        opcode: u16,
        queued_before: u64,
        iface: InterfaceId,
    ) -> Option<DispatchOutcome> {
        if queued_before != self.queued_count {
            return Some(self.violation(ViolationReason::StateViolation, opcode, target.get()));
        }
        if !self.role.shell || !self.config.supports_shell_extension {
            return Some(self.reply_err(
                CallError::PermissionDenied,
                u32::from(iface.number()),
                false,
            ));
        }
        None
    }

    fn alloc_client_object(
        &mut self,
        target: ObjectId,
        opcode: u16,
        new_id: ObjectId,
        iface: InterfaceId,
        version: u32,
    ) -> Option<DispatchOutcome> {
        if self.force_oom {
            return Some(self.reply_err(CallError::OutOfMemory, 0, false));
        }
        self.table
            .insert_client(new_id, iface, version)
            .err()
            .map(|reason| self.violation(reason, opcode, target.get()))
    }

    fn bind_singleton(
        &mut self,
        target: ObjectId,
        opcode: u16,
        occupied: bool,
        new_id: ObjectId,
        iface: InterfaceId,
        version: u32,
    ) -> Option<DispatchOutcome> {
        if occupied {
            return Some(self.violation(ViolationReason::StateViolation, opcode, target.get()));
        }
        self.alloc_client_object(target, opcode, new_id, iface, version)
    }

    fn handle_bind(
        &mut self,
        target: ObjectId,
        opcode: u16,
        queued_before: u64,
        raw_interface: u16,
        version: u32,
        new_id: ObjectId,
    ) -> DispatchOutcome {
        if let Err(reason) = self.check_call_common(queued_before, new_id, version) {
            return self.violation(reason, opcode, target.get());
        }
        if raw_interface == 0 {
            return self.violation(ViolationReason::OutOfRange, opcode, target.get());
        }
        if InterfaceId::is_shell_extension(raw_interface) {
            if !self.config.supports_shell_extension {
                return self.reply_err(CallError::Unsupported, u32::from(raw_interface), false);
            }
            if !self.role.shell {
                return self.reply_err(
                    CallError::PermissionDenied,
                    u32::from(raw_interface),
                    false,
                );
            }
            if raw_interface == InterfaceId::ShellManager.number() {
                let max = self.config.max_version(InterfaceId::ShellManager);
                if max == 0 || version > max {
                    return self.reply_err(CallError::Unsupported, u32::from(raw_interface), false);
                }
                if self.shell_manager.is_some() {
                    return self.violation(ViolationReason::StateViolation, opcode, target.get());
                }
                if self.force_oom {
                    return self.reply_err(CallError::OutOfMemory, 0, false);
                }
                if let Err(reason) =
                    self.table
                        .insert_client(new_id, InterfaceId::ShellManager, version)
                {
                    return self.violation(reason, opcode, target.get());
                }
                self.shell_manager = Some(new_id);
                return self.reply_ok();
            }
            if raw_interface == InterfaceId::ShellSurface.number() {
                return self.reply_err(CallError::InvalidArgument, 0, false);
            }
            return self.reply_err(CallError::Unsupported, u32::from(raw_interface), false);
        }
        let Ok(iface) = InterfaceId::from_raw(raw_interface) else {
            return self.reply_err(CallError::Unsupported, u32::from(raw_interface), false);
        };
        if iface.is_reserved() {
            return self.reply_err(CallError::Unsupported, u32::from(raw_interface), false);
        }
        let max = self.offered_version(iface);
        if max == 0 || version > max {
            return self.reply_err(CallError::Unsupported, u32::from(raw_interface), false);
        }
        match iface {
            InterfaceId::Seat => {
                if let Some(out) =
                    self.bind_singleton(target, opcode, self.seat.is_some(), new_id, iface, version)
                {
                    return out;
                }
                self.seat = Some(new_id);
                self.reply_ok()
            }
            InterfaceId::Clipboard => {
                if let Some(out) = self.bind_singleton(
                    target,
                    opcode,
                    self.clipboard.is_some(),
                    new_id,
                    iface,
                    version,
                ) {
                    return out;
                }
                self.clipboard = Some(new_id);
                self.reply_ok()
            }
            InterfaceId::Output | InterfaceId::FrameCredit => {
                if let Some(out) = self.alloc_client_object(target, opcode, new_id, iface, version)
                {
                    return out;
                }
                self.reply_ok()
            }
            _ => self.reply_err(CallError::InvalidArgument, 0, false),
        }
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "mirrors the CreateBuffer call parameters plus transport memory size"
    )]
    fn handle_create_buffer(
        &mut self,
        target: ObjectId,
        opcode: u16,
        queued_before: u64,
        new_id: ObjectId,
        version: u32,
        width: u32,
        height: u32,
        stride: u32,
        format: kosmo_types::PixelFormat,
        attached_memory_bytes: usize,
    ) -> DispatchOutcome {
        if let Err(reason) = self.check_call_common(queued_before, new_id, version) {
            return self.violation(reason, opcode, target.get());
        }
        let max = self.config.max_version(InterfaceId::Buffer);
        if max == 0 || version > max {
            return self.reply_err(
                CallError::Unsupported,
                u32::from(InterfaceId::Buffer.number()),
                false,
            );
        }
        let Ok(desc): Result<BufferDesc, CallError> =
            validate_create_buffer_desc(width, height, stride, format)
        else {
            return self.reply_err(CallError::InvalidArgument, 0, false);
        };
        if !self.config.formats.contains(desc.format()) {
            return self.reply_err(CallError::InvalidArgument, 0, false);
        }
        if (attached_memory_bytes as u64) < u64::from(desc.byte_len()) {
            return self.reply_err(CallError::InvalidArgument, 0, false);
        }
        let current_buffers = self.buffers.iter().flatten().count() as u32;
        if current_buffers >= self.config.quotas.max_buffers {
            return self.reply_err(CallError::QuotaExceeded, QuotaKind::Buffers.code(), false);
        }
        let added_bytes = u64::from(desc.byte_len());
        if self.buffer_bytes_used.saturating_add(added_bytes) > self.config.quotas.max_buffer_bytes
        {
            return self.reply_err(
                CallError::QuotaExceeded,
                QuotaKind::BufferBytes.code(),
                false,
            );
        }
        if self.force_oom {
            return self.reply_err(CallError::OutOfMemory, 0, false);
        }
        let Some(slot) = self.buffers.iter_mut().find(|slot| slot.is_none()) else {
            return self.reply_err(CallError::OutOfMemory, 0, false);
        };
        if let Err(reason) = self
            .table
            .insert_client(new_id, InterfaceId::Buffer, version)
        {
            return self.violation(reason, opcode, target.get());
        }
        *slot = Some(BufferTrack {
            id: new_id,
            bytes: added_bytes,
            committed: false,
        });
        self.buffer_bytes_used = self.buffer_bytes_used.saturating_add(added_bytes);
        self.reply_ok()
    }

    fn handle_create_surface(
        &mut self,
        target: ObjectId,
        opcode: u16,
        queued_before: u64,
        new_id: ObjectId,
        version: u32,
    ) -> DispatchOutcome {
        if let Err(reason) = self.check_call_common(queued_before, new_id, version) {
            return self.violation(reason, opcode, target.get());
        }
        let max = self.config.max_version(InterfaceId::Surface);
        if max == 0 || version > max {
            return self.reply_err(
                CallError::Unsupported,
                u32::from(InterfaceId::Surface.number()),
                false,
            );
        }
        let current_surfaces = self.surfaces.iter().flatten().count() as u32;
        if current_surfaces >= self.config.quotas.max_surfaces {
            return self.reply_err(CallError::QuotaExceeded, QuotaKind::Surfaces.code(), false);
        }
        if self.force_oom {
            return self.reply_err(CallError::OutOfMemory, 0, false);
        }
        let Some(slot) = self.surfaces.iter_mut().find(|slot| slot.is_none()) else {
            return self.reply_err(CallError::OutOfMemory, 0, false);
        };
        if let Err(reason) = self
            .table
            .insert_client(new_id, InterfaceId::Surface, version)
        {
            return self.violation(reason, opcode, target.get());
        }
        *slot = Some(SurfaceTrack {
            id: new_id,
            role: SurfaceRoleState::NoRole,
            last_seq: None,
        });
        self.reply_ok()
    }

    fn handle_create_app_view(
        &mut self,
        target: ObjectId,
        opcode: u16,
        queued_before: u64,
        new_id: ObjectId,
        version: u32,
        surface_id: ObjectId,
    ) -> DispatchOutcome {
        if let Err(reason) = self.check_call_common(queued_before, new_id, version) {
            return self.violation(reason, opcode, target.get());
        }
        if let Err(reason) = self.table.get_kind(surface_id, InterfaceId::Surface) {
            return self.violation(reason, opcode, target.get());
        }
        if !self.role.application {
            return self.reply_err(
                CallError::PermissionDenied,
                u32::from(InterfaceId::AppView.number()),
                false,
            );
        }
        let max = self.config.max_version(InterfaceId::AppView);
        if max == 0 || version > max {
            return self.reply_err(
                CallError::Unsupported,
                u32::from(InterfaceId::AppView.number()),
                false,
            );
        }
        if self.views_count >= self.config.quotas.max_views {
            return self.reply_err(CallError::QuotaExceeded, QuotaKind::Views.code(), false);
        }
        let Some(surf_idx) = self
            .surfaces
            .iter()
            .position(|slot| slot.is_some_and(|s| s.id == surface_id))
        else {
            return self.violation(ViolationReason::UnknownObject, opcode, target.get());
        };
        if let Some(surface) = self.surfaces[surf_idx]
            && !matches!(surface.role, SurfaceRoleState::NoRole)
        {
            return self.violation(ViolationReason::StateViolation, opcode, target.get());
        }
        if self.force_oom {
            return self.reply_err(CallError::OutOfMemory, 0, false);
        }
        if let Err(reason) = self
            .table
            .insert_client(new_id, InterfaceId::AppView, version)
        {
            return self.violation(reason, opcode, target.get());
        }
        if let Some(surface) = &mut self.surfaces[surf_idx] {
            surface.role = SurfaceRoleState::AppView(new_id);
        }
        self.views_count = self.views_count.saturating_add(1);
        self.reply_ok()
    }

    fn handle_get_keyboard(
        &mut self,
        target: ObjectId,
        opcode: u16,
        queued_before: u64,
        new_id: ObjectId,
        version: u32,
    ) -> DispatchOutcome {
        if let Err(reason) = self.check_call_common(queued_before, new_id, version) {
            return self.violation(reason, opcode, target.get());
        }
        let max = self.config.max_version(InterfaceId::Keyboard);
        if max == 0 || version > max {
            return self.reply_err(
                CallError::Unsupported,
                u32::from(InterfaceId::Keyboard.number()),
                false,
            );
        }
        if self.keyboard.is_some() {
            return self.violation(ViolationReason::StateViolation, opcode, target.get());
        }
        if self.force_oom {
            return self.reply_err(CallError::OutOfMemory, 0, false);
        }
        if let Err(reason) = self
            .table
            .insert_client(new_id, InterfaceId::Keyboard, version)
        {
            return self.violation(reason, opcode, target.get());
        }
        self.keyboard = Some(new_id);
        self.reply_ok()
    }

    fn handle_surface_commit(
        &mut self,
        target: ObjectId,
        opcode: u16,
        seq: u64,
        buffer_id: ObjectId,
    ) -> DispatchOutcome {
        if let Err(reason) = self.table.get_kind(buffer_id, InterfaceId::Buffer) {
            return self.violation(reason, opcode, target.get());
        }
        let Some(surf_idx) = self
            .surfaces
            .iter()
            .position(|slot| slot.is_some_and(|s| s.id == target))
        else {
            return self.violation(ViolationReason::UnknownObject, opcode, target.get());
        };
        let Some(surface) = self.surfaces[surf_idx] else {
            return self.violation(ViolationReason::UnknownObject, opcode, target.get());
        };
        if !matches!(
            surface.role,
            SurfaceRoleState::AppView(_)
                | SurfaceRoleState::ShellSurface(_)
                | SurfaceRoleState::Popup(_)
        ) {
            return self.violation(ViolationReason::StateViolation, opcode, target.get());
        }
        if let Some(prev_seq) = surface.last_seq
            && seq <= prev_seq
        {
            return self.violation(ViolationReason::StateViolation, opcode, target.get());
        }
        let Some(buf_idx) = self
            .buffers
            .iter()
            .position(|slot| slot.is_some_and(|b| b.id == buffer_id))
        else {
            return self.violation(ViolationReason::UnknownObject, opcode, target.get());
        };
        let Some(buf) = self.buffers[buf_idx] else {
            return self.violation(ViolationReason::UnknownObject, opcode, target.get());
        };
        if buf.committed {
            return self.violation(ViolationReason::StateViolation, opcode, target.get());
        }
        if let Some(surface_mut) = &mut self.surfaces[surf_idx] {
            surface_mut.last_seq = Some(seq);
        }
        if let Some(buf_mut) = &mut self.buffers[buf_idx] {
            buf_mut.committed = true;
        }
        DispatchOutcome::Accepted
    }

    /// Marks a committed buffer as released (`Buffer.Released` consumed by client).
    pub fn release_buffer(&mut self, buffer_id: ObjectId) -> bool {
        for slot in &mut self.buffers {
            if let Some(buf) = slot
                && buf.id == buffer_id
            {
                buf.committed = false;
                return true;
            }
        }
        false
    }

    /// Emits `Session.Violation` for a `BufferFault` (`72`) during latch copy and closes session.
    pub fn report_buffer_fault(&mut self, buffer_id: ObjectId) -> Event {
        self.phase = SessionPhase::Closed;
        Event::Violation {
            reason: ViolationReason::BufferFault,
            opcode: crate::messages::surface_req::COMMIT,
            object: buffer_id.get(),
        }
    }

    fn handle_buffer_destroy(&mut self, target: ObjectId, opcode: u16) -> DispatchOutcome {
        let Some(idx) = self
            .buffers
            .iter()
            .position(|slot| slot.is_some_and(|b| b.id == target))
        else {
            return self.violation(ViolationReason::UnknownObject, opcode, target.get());
        };
        if let Some(buf) = self.buffers[idx] {
            if buf.committed {
                return self.violation(ViolationReason::StateViolation, opcode, target.get());
            }
            self.buffer_bytes_used = self.buffer_bytes_used.saturating_sub(buf.bytes);
            self.buffers[idx] = None;
        }
        self.table.remove(target);
        DispatchOutcome::Accepted
    }

    fn handle_surface_destroy(&mut self, target: ObjectId) -> DispatchOutcome {
        if let Some(idx) = self
            .surfaces
            .iter()
            .position(|slot| slot.is_some_and(|s| s.id == target))
        {
            if let Some(SurfaceTrack {
                role:
                    SurfaceRoleState::AppView(view_id)
                    | SurfaceRoleState::ShellSurface(view_id)
                    | SurfaceRoleState::Popup(view_id),
                ..
            }) = self.surfaces[idx]
            {
                let counts_as_view = !matches!(
                    self.surfaces[idx],
                    Some(SurfaceTrack {
                        role: SurfaceRoleState::Popup(_),
                        ..
                    })
                );
                self.table.remove(view_id);
                if counts_as_view {
                    self.views_count = self.views_count.saturating_sub(1);
                }
            }
            self.surfaces[idx] = None;
        }
        self.table.remove(target);
        DispatchOutcome::Accepted
    }

    fn handle_app_view_destroy(&mut self, target: ObjectId) -> DispatchOutcome {
        for slot in &mut self.surfaces {
            if let Some(surface) = slot
                && surface.role == SurfaceRoleState::AppView(target)
            {
                surface.role = SurfaceRoleState::RoleLost;
            }
        }
        self.views_count = self.views_count.saturating_sub(1);
        self.table.remove(target);
        DispatchOutcome::Accepted
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "mirrors the CreatePopup call wire arguments"
    )]
    fn handle_create_popup(
        &mut self,
        target: ObjectId,
        opcode: u16,
        queued_before: u64,
        new_id: ObjectId,
        version: u32,
        surface_id: ObjectId,
        parent_id: ObjectId,
        anchor_width: u32,
        anchor_height: u32,
        width: u32,
        height: u32,
    ) -> DispatchOutcome {
        if let Err(reason) = self.check_call_common(queued_before, new_id, version) {
            return self.violation(reason, opcode, target.get());
        }
        if let Err(reason) = self.table.get_kind(surface_id, InterfaceId::Surface) {
            return self.violation(reason, opcode, target.get());
        }
        if let Err(reason) = self.table.get_kind(parent_id, InterfaceId::Surface) {
            return self.violation(reason, opcode, target.get());
        }
        let max = self.config.max_version(InterfaceId::Popup);
        if max == 0 || version > max {
            return self.reply_err(
                CallError::Unsupported,
                u32::from(InterfaceId::Popup.number()),
                false,
            );
        }
        if anchor_width == 0 || anchor_height == 0 || width == 0 || height == 0 {
            return self.reply_err(CallError::InvalidArgument, 0, false);
        }
        let Some(surf_idx) = self
            .surfaces
            .iter()
            .position(|slot| slot.is_some_and(|s| s.id == surface_id))
        else {
            return self.violation(ViolationReason::UnknownObject, opcode, target.get());
        };
        if let Some(surface) = self.surfaces[surf_idx]
            && !matches!(surface.role, SurfaceRoleState::NoRole)
        {
            return self.violation(ViolationReason::StateViolation, opcode, target.get());
        }
        if self.force_oom {
            return self.reply_err(CallError::OutOfMemory, 0, false);
        }
        if let Err(reason) = self
            .table
            .insert_client(new_id, InterfaceId::Popup, version)
        {
            return self.violation(reason, opcode, target.get());
        }
        if let Some(surface) = &mut self.surfaces[surf_idx] {
            surface.role = SurfaceRoleState::Popup(new_id);
        }
        self.reply_ok()
    }

    fn handle_popup_destroy(&mut self, target: ObjectId) -> DispatchOutcome {
        for slot in &mut self.surfaces {
            if let Some(surface) = slot
                && surface.role == SurfaceRoleState::Popup(target)
            {
                surface.role = SurfaceRoleState::RoleLost;
            }
        }
        self.table.remove(target);
        DispatchOutcome::Accepted
    }

    fn handle_create_dialog(
        &mut self,
        target: ObjectId,
        opcode: u16,
        queued_before: u64,
        new_id: ObjectId,
        version: u32,
        surface_id: ObjectId,
    ) -> DispatchOutcome {
        if let Err(reason) = self.check_call_common(queued_before, new_id, version) {
            return self.violation(reason, opcode, target.get());
        }
        if let Err(reason) = self.table.get_kind(surface_id, InterfaceId::Surface) {
            return self.violation(reason, opcode, target.get());
        }
        if !self.role.application {
            return self.reply_err(
                CallError::PermissionDenied,
                u32::from(InterfaceId::AppView.number()),
                false,
            );
        }
        if version < 2 {
            return self.reply_err(CallError::InvalidArgument, 0, false);
        }
        let max = self.config.max_version(InterfaceId::AppView);
        if max == 0 || version > max {
            return self.reply_err(
                CallError::Unsupported,
                u32::from(InterfaceId::AppView.number()),
                false,
            );
        }
        if self.views_count >= self.config.quotas.max_views {
            return self.reply_err(CallError::QuotaExceeded, QuotaKind::Views.code(), false);
        }
        let Some(surf_idx) = self
            .surfaces
            .iter()
            .position(|slot| slot.is_some_and(|s| s.id == surface_id))
        else {
            return self.violation(ViolationReason::UnknownObject, opcode, target.get());
        };
        if let Some(surface) = self.surfaces[surf_idx]
            && !matches!(surface.role, SurfaceRoleState::NoRole)
        {
            return self.violation(ViolationReason::StateViolation, opcode, target.get());
        }
        if self.force_oom {
            return self.reply_err(CallError::OutOfMemory, 0, false);
        }
        if let Err(reason) = self
            .table
            .insert_client(new_id, InterfaceId::AppView, version)
        {
            return self.violation(reason, opcode, target.get());
        }
        if let Some(surface) = &mut self.surfaces[surf_idx] {
            surface.role = SurfaceRoleState::AppView(new_id);
        }
        self.views_count = self.views_count.saturating_add(1);
        self.reply_ok()
    }

    fn handle_surface_create_child(
        &mut self,
        target: ObjectId,
        opcode: u16,
        queued_before: u64,
        new_id: ObjectId,
        version: u32,
        child_iface: InterfaceId,
    ) -> DispatchOutcome {
        if let Err(reason) = self.check_call_common(queued_before, new_id, version) {
            return self.violation(reason, opcode, target.get());
        }
        let Some(surf_idx) = self
            .surfaces
            .iter()
            .position(|slot| slot.is_some_and(|s| s.id == target))
        else {
            return self.violation(ViolationReason::UnknownObject, opcode, target.get());
        };
        if let Some(surface) = self.surfaces[surf_idx]
            && !matches!(
                surface.role,
                SurfaceRoleState::AppView(_)
                    | SurfaceRoleState::ShellSurface(_)
                    | SurfaceRoleState::Popup(_)
            )
        {
            return self.violation(ViolationReason::StateViolation, opcode, target.get());
        }
        let max = self.offered_version(child_iface);
        if max == 0 || version > max {
            return self.reply_err(
                CallError::Unsupported,
                u32::from(child_iface.number()),
                false,
            );
        }
        if self.force_oom {
            return self.reply_err(CallError::OutOfMemory, 0, false);
        }
        if let Err(reason) = self.table.insert_client(new_id, child_iface, version) {
            return self.violation(reason, opcode, target.get());
        }
        self.reply_ok()
    }

    fn handle_shell_request(
        &mut self,
        target: ObjectId,
        opcode: u16,
        request: ShellRequest,
    ) -> DispatchOutcome {
        match request {
            ShellRequest::CreateShellSurface {
                queued_before,
                new_id,
                version,
                surface,
                role: _,
            } => {
                if let Err(reason) = self.check_call_common(queued_before, new_id, version) {
                    return self.violation(reason, opcode, target.get());
                }
                if let Err(reason) = self.table.get_kind(surface, InterfaceId::Surface) {
                    return self.violation(reason, opcode, target.get());
                }
                if !self.role.shell || !self.config.supports_shell_extension {
                    return self.reply_err(
                        CallError::PermissionDenied,
                        u32::from(InterfaceId::ShellSurface.number()),
                        false,
                    );
                }
                let max = self.config.max_version(InterfaceId::ShellSurface);
                if max == 0 || version > max {
                    return self.reply_err(
                        CallError::Unsupported,
                        u32::from(InterfaceId::ShellSurface.number()),
                        false,
                    );
                }
                if self.views_count >= self.config.quotas.max_views {
                    return self.reply_err(
                        CallError::QuotaExceeded,
                        QuotaKind::Views.code(),
                        false,
                    );
                }
                let Some(surf_idx) = self
                    .surfaces
                    .iter()
                    .position(|slot| slot.is_some_and(|s| s.id == surface))
                else {
                    return self.violation(ViolationReason::UnknownObject, opcode, target.get());
                };
                if let Some(surf) = self.surfaces[surf_idx]
                    && !matches!(surf.role, SurfaceRoleState::NoRole)
                {
                    return self.violation(ViolationReason::StateViolation, opcode, target.get());
                }
                if self.force_oom {
                    return self.reply_err(CallError::OutOfMemory, 0, false);
                }
                if let Err(reason) =
                    self.table
                        .insert_client(new_id, InterfaceId::ShellSurface, version)
                {
                    return self.violation(reason, opcode, target.get());
                }
                if let Some(surf) = &mut self.surfaces[surf_idx] {
                    surf.role = SurfaceRoleState::ShellSurface(new_id);
                }
                self.views_count = self.views_count.saturating_add(1);
                self.reply_ok()
            }
            ShellRequest::ActivateView {
                queued_before,
                view_id,
            }
            | ShellRequest::FocusView {
                queued_before,
                view_id,
            } => {
                if let Some(out) =
                    self.check_shell_call(target, opcode, queued_before, InterfaceId::ShellManager)
                {
                    if queued_before == self.queued_count && view_id == 0 {
                        return self.violation(ViolationReason::OutOfRange, opcode, target.get());
                    }
                    return out;
                }
                if view_id == 0 {
                    return self.violation(ViolationReason::OutOfRange, opcode, target.get());
                }
                self.reply_ok()
            }
            ShellRequest::AddLogicalOutput {
                queued_before,
                width,
                height,
                scale_num,
                scale_den,
                ..
            } => {
                if let Some(out) =
                    self.check_shell_call(target, opcode, queued_before, InterfaceId::ShellManager)
                {
                    return out;
                }
                if width == 0 || height == 0 || scale_num == 0 || scale_den == 0 {
                    return self.reply_err(CallError::InvalidArgument, 0, false);
                }
                self.reply_ok()
            }
            ShellRequest::RemoveLogicalOutput {
                queued_before,
                output_id,
            } => {
                if queued_before != self.queued_count {
                    return self.violation(ViolationReason::StateViolation, opcode, target.get());
                }
                if output_id == 0 {
                    return self.violation(ViolationReason::OutOfRange, opcode, target.get());
                }
                if let Some(out) =
                    self.check_shell_call(target, opcode, queued_before, InterfaceId::ShellManager)
                {
                    return out;
                }
                self.reply_ok()
            }
            ShellRequest::RequestStop { queued_before, .. } => {
                if let Some(out) =
                    self.check_shell_call(target, opcode, queued_before, InterfaceId::ShellManager)
                {
                    return out;
                }
                self.reply_ok()
            }
            ShellRequest::DestroyManager => {
                self.shell_manager = None;
                self.table.remove(target);
                DispatchOutcome::Accepted
            }
            ShellRequest::SetPlacement {
                queued_before,
                layer,
                x,
                y,
                width,
                height,
            }
            | ShellRequest::SetPlacementV2 {
                queued_before,
                layer,
                x,
                y,
                width,
                height,
                ..
            } => {
                if let Some(out) =
                    self.check_shell_call(target, opcode, queued_before, InterfaceId::ShellSurface)
                {
                    return out;
                }
                let layer_denied = if matches!(request, ShellRequest::SetPlacementV2 { .. }) {
                    !matches!(
                        layer,
                        ShellLayer::Background | ShellLayer::Shell | ShellLayer::Overlay
                    )
                } else {
                    layer != ShellLayer::Shell
                };
                if layer_denied {
                    return self.reply_err(
                        CallError::PermissionDenied,
                        u32::from(InterfaceId::ShellSurface.number()),
                        false,
                    );
                }
                if width == 0
                    || height == 0
                    || x.checked_add(width).is_none()
                    || y.checked_add(height).is_none()
                {
                    return self.reply_err(CallError::InvalidArgument, 0, false);
                }
                self.reply_ok()
            }
            ShellRequest::SetVisible { queued_before, .. } => {
                if let Some(out) =
                    self.check_shell_call(target, opcode, queued_before, InterfaceId::ShellSurface)
                {
                    return out;
                }
                self.reply_ok()
            }
            ShellRequest::SetLayer {
                queued_before,
                layer,
            } => {
                if let Some(out) =
                    self.check_shell_call(target, opcode, queued_before, InterfaceId::ShellSurface)
                {
                    return out;
                }
                if !matches!(
                    layer,
                    ShellLayer::Background | ShellLayer::Shell | ShellLayer::Overlay
                ) {
                    return self.reply_err(
                        CallError::PermissionDenied,
                        u32::from(InterfaceId::ShellSurface.number()),
                        false,
                    );
                }
                self.reply_ok()
            }
            ShellRequest::DestroySurface => {
                for slot in &mut self.surfaces {
                    if let Some(surface) = slot
                        && surface.role == SurfaceRoleState::ShellSurface(target)
                    {
                        surface.role = SurfaceRoleState::RoleLost;
                    }
                }
                self.views_count = self.views_count.saturating_sub(1);
                self.table.remove(target);
                DispatchOutcome::Accepted
            }
        }
    }
}

fn peek_header_fields(bytes: &[u8]) -> (u32, u16) {
    let obj = bytes
        .get(0..4)
        .map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let op = bytes
        .get(4..6)
        .map_or(0, |b| u16::from_le_bytes([b[0], b[1]]));
    (obj, op)
}

#[cfg(test)]
mod tests {
    use kosmo_types::{Epoch, PixelFormat};

    use super::*;
    use crate::bounds::{MAX_FRAME, PROTOCOL_MAJOR};
    use crate::codec::{decode_request, encode_request};
    use crate::error::WireErrorCode;
    use crate::types::DamageRectList;
    use crate::wire::FrameHeader;

    fn test_config() -> ServerConfig {
        let mut cfg = ServerConfig::v0_default(Epoch::new(1));
        cfg.max_session_version = 3;
        cfg.max_versions = [3, 2, 3, 2, 2, 2];
        cfg
    }

    fn established_app_session() -> SessionNegotiator {
        let mut neg = SessionNegotiator::new(test_config(), SessionRole::APPLICATION);
        let out = neg.handle_request(
            ObjectId::SESSION,
            Request::Hello {
                queued_before: 0,
                major: PROTOCOL_MAJOR,
                session_version: 3,
            },
            0,
            0,
        );
        assert!(matches!(out, DispatchOutcome::Welcome(_)));
        neg
    }

    #[test]
    fn negotiation_n01_hello_major_mismatch_returns_version_mismatch_and_closes() {
        let mut neg = SessionNegotiator::new(test_config(), SessionRole::APPLICATION);
        let out = neg.handle_request(
            ObjectId::SESSION,
            Request::Hello {
                queued_before: 0,
                major: 1,
                session_version: 1,
            },
            0,
            0,
        );
        assert_eq!(
            out,
            DispatchOutcome::Reply {
                event: Event::Reply {
                    status: ReplyStatus::Error(CallError::VersionMismatch),
                    detail: 0,
                },
                close_connection: true,
            }
        );
        assert_eq!(neg.phase(), SessionPhase::Closed);
    }

    #[test]
    fn negotiation_n02_hello_client_version_lower_takes_client_version() {
        let mut neg = SessionNegotiator::new(test_config(), SessionRole::APPLICATION);
        let out = neg.handle_request(
            ObjectId::SESSION,
            Request::Hello {
                queued_before: 0,
                major: 0,
                session_version: 2,
            },
            0,
            0,
        );
        match out {
            DispatchOutcome::Welcome(Event::Welcome {
                session_version, ..
            }) => assert_eq!(session_version, 2),
            other => panic!("unexpected outcome: {other:?}"),
        }
        assert_eq!(neg.session_version(), Some(2));
    }

    #[test]
    fn negotiation_n03_hello_client_version_higher_clamps_to_server_max() {
        let mut neg = SessionNegotiator::new(test_config(), SessionRole::APPLICATION);
        let out = neg.handle_request(
            ObjectId::SESSION,
            Request::Hello {
                queued_before: 0,
                major: 0,
                session_version: 9,
            },
            0,
            0,
        );
        match out {
            DispatchOutcome::Welcome(Event::Welcome {
                session_version, ..
            }) => assert_eq!(session_version, 3),
            other => panic!("unexpected outcome: {other:?}"),
        }
        assert_eq!(neg.session_version(), Some(3));
    }

    #[test]
    fn negotiation_n04_bind_at_welcome_listed_max_pins_version() {
        let mut neg = established_app_session();
        let seat_id = ObjectId::new(2).unwrap();
        let out = neg.handle_request(
            ObjectId::SESSION,
            Request::Bind {
                queued_before: 0,
                interface: InterfaceId::Seat.number(),
                version: 2,
                new_id: seat_id,
            },
            0,
            0,
        );
        assert!(matches!(
            out,
            DispatchOutcome::Reply {
                event: Event::Reply {
                    status: ReplyStatus::Ok,
                    ..
                },
                close_connection: false
            }
        ));
        assert_eq!(
            neg.object_table().get(seat_id),
            Some((InterfaceId::Seat, 2))
        );
    }

    #[test]
    fn negotiation_n05_bind_below_welcome_listed_max_pins_requested_version() {
        let mut neg = established_app_session();
        let seat_id = ObjectId::new(2).unwrap();
        let chosen = negotiate_client_version(1, 2).unwrap();
        assert_eq!(chosen, 1);
        let out = neg.handle_request(
            ObjectId::SESSION,
            Request::Bind {
                queued_before: 0,
                interface: InterfaceId::Seat.number(),
                version: chosen,
                new_id: seat_id,
            },
            0,
            0,
        );
        assert!(matches!(
            out,
            DispatchOutcome::Reply {
                event: Event::Reply {
                    status: ReplyStatus::Ok,
                    ..
                },
                ..
            }
        ));
        assert_eq!(
            neg.object_table().get(seat_id),
            Some((InterfaceId::Seat, 1))
        );
    }

    #[test]
    fn negotiation_n06_bind_above_welcome_listed_max_returns_unsupported() {
        let mut neg = established_app_session();
        let seat_id = ObjectId::new(2).unwrap();
        let out = neg.handle_request(
            ObjectId::SESSION,
            Request::Bind {
                queued_before: 0,
                interface: InterfaceId::Seat.number(),
                version: 5,
                new_id: seat_id,
            },
            0,
            0,
        );
        assert_eq!(
            out,
            DispatchOutcome::Reply {
                event: Event::Reply {
                    status: ReplyStatus::Error(CallError::Unsupported),
                    detail: u32::from(InterfaceId::Seat.number()),
                },
                close_connection: false,
            }
        );
        assert_eq!(neg.object_table().get(seat_id), None);
        assert_eq!(neg.phase(), SessionPhase::Established);
    }

    #[test]
    fn negotiation_n07_bind_version_zero_triggers_out_of_range_violation() {
        let mut neg = established_app_session();
        let seat_id = ObjectId::new(2).unwrap();
        let out = neg.handle_request(
            ObjectId::SESSION,
            Request::Bind {
                queued_before: 0,
                interface: InterfaceId::Seat.number(),
                version: 0,
                new_id: seat_id,
            },
            0,
            0,
        );
        assert_eq!(
            out,
            DispatchOutcome::Violation(Event::Violation {
                reason: ViolationReason::OutOfRange,
                opcode: crate::messages::session_req::BIND,
                object: ObjectId::SESSION.get(),
            })
        );
        assert_eq!(neg.phase(), SessionPhase::Closed);

        let mut neg_reserved = established_app_session();
        let out_reserved = neg_reserved.handle_request(
            ObjectId::SESSION,
            Request::Bind {
                queued_before: 0,
                interface: 7,
                version: 0,
                new_id: seat_id,
            },
            0,
            0,
        );
        assert_eq!(
            out_reserved,
            DispatchOutcome::Violation(Event::Violation {
                reason: ViolationReason::OutOfRange,
                opcode: crate::messages::session_req::BIND,
                object: ObjectId::SESSION.get(),
            })
        );
        assert_eq!(neg_reserved.phase(), SessionPhase::Closed);
    }

    #[test]
    fn negotiation_n08_bind_reserved_unlisted_interface_returns_unsupported() {
        let mut neg = established_app_session();
        let id = ObjectId::new(2).unwrap();
        let out = neg.handle_request(
            ObjectId::SESSION,
            Request::Bind {
                queued_before: 0,
                interface: 7,
                version: 1,
                new_id: id,
            },
            0,
            0,
        );
        assert_eq!(
            out,
            DispatchOutcome::Reply {
                event: Event::Reply {
                    status: ReplyStatus::Error(CallError::Unsupported),
                    detail: 7,
                },
                close_connection: false,
            }
        );
        assert_eq!(neg.phase(), SessionPhase::Established);
    }

    #[test]
    fn negotiation_n09_bind_disallowed_shell_extension_returns_permission_denied() {
        let mut neg = established_app_session();
        let id = ObjectId::new(2).unwrap();
        let out = neg.handle_request(
            ObjectId::SESSION,
            Request::Bind {
                queued_before: 0,
                interface: 0x0100,
                version: 1,
                new_id: id,
            },
            0,
            0,
        );
        assert_eq!(
            out,
            DispatchOutcome::Reply {
                event: Event::Reply {
                    status: ReplyStatus::Error(CallError::PermissionDenied),
                    detail: 0x0100,
                },
                close_connection: false,
            }
        );
        assert_eq!(neg.phase(), SessionPhase::Established);
    }

    #[test]
    fn negotiation_n10_two_objects_of_same_interface_keep_distinct_versions() {
        let mut neg = established_app_session();
        let s1 = ObjectId::new(2).unwrap();
        let s2 = ObjectId::new(3).unwrap();
        let out1 = neg.handle_request(
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 0,
                new_id: s1,
                version: 1,
            },
            0,
            0,
        );
        let out2 = neg.handle_request(
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 0,
                new_id: s2,
                version: 3,
            },
            0,
            0,
        );
        assert!(matches!(
            out1,
            DispatchOutcome::Reply {
                event: Event::Reply {
                    status: ReplyStatus::Ok,
                    ..
                },
                ..
            }
        ));
        assert!(matches!(
            out2,
            DispatchOutcome::Reply {
                event: Event::Reply {
                    status: ReplyStatus::Ok,
                    ..
                },
                ..
            }
        ));
        assert_eq!(neg.object_table().get(s1), Some((InterfaceId::Surface, 1)));
        assert_eq!(neg.object_table().get(s2), Some((InterfaceId::Surface, 3)));
    }

    #[test]
    fn error_e01_version_mismatch() {
        assert_eq!(
            WireErrorCode::from_code(1),
            Some(WireErrorCode::ClassA(CallError::VersionMismatch))
        );
        let mut neg = SessionNegotiator::new(test_config(), SessionRole::APPLICATION);
        let out = neg.handle_request(
            ObjectId::SESSION,
            Request::Hello {
                queued_before: 0,
                major: 2,
                session_version: 1,
            },
            0,
            0,
        );
        assert_eq!(
            out,
            DispatchOutcome::Reply {
                event: Event::Reply {
                    status: ReplyStatus::Error(CallError::VersionMismatch),
                    detail: 0,
                },
                close_connection: true,
            }
        );
    }

    #[test]
    fn error_e02_unsupported() {
        assert_eq!(
            WireErrorCode::from_code(2),
            Some(WireErrorCode::ClassA(CallError::Unsupported))
        );
        let mut neg = established_app_session();
        let out = neg.handle_request(
            ObjectId::SESSION,
            Request::Bind {
                queued_before: 0,
                interface: 7,
                version: 1,
                new_id: ObjectId::new(2).unwrap(),
            },
            0,
            0,
        );
        assert_eq!(
            out,
            DispatchOutcome::Reply {
                event: Event::Reply {
                    status: ReplyStatus::Error(CallError::Unsupported),
                    detail: 7,
                },
                close_connection: false,
            }
        );
    }

    #[test]
    fn error_e03_permission_denied() {
        assert_eq!(
            WireErrorCode::from_code(3),
            Some(WireErrorCode::ClassA(CallError::PermissionDenied))
        );
        let mut neg = SessionNegotiator::new(test_config(), SessionRole::SHELL);
        let _ = neg.handle_request(
            ObjectId::SESSION,
            Request::Hello {
                queued_before: 0,
                major: 0,
                session_version: 1,
            },
            0,
            0,
        );
        let surf = ObjectId::new(2).unwrap();
        let _ = neg.handle_request(
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 0,
                new_id: surf,
                version: 1,
            },
            0,
            0,
        );
        let out = neg.handle_request(
            ObjectId::SESSION,
            Request::CreateAppView {
                queued_before: 0,
                new_id: ObjectId::new(3).unwrap(),
                version: 1,
                surface: surf,
            },
            0,
            0,
        );
        assert_eq!(
            out,
            DispatchOutcome::Reply {
                event: Event::Reply {
                    status: ReplyStatus::Error(CallError::PermissionDenied),
                    detail: u32::from(InterfaceId::AppView.number()),
                },
                close_connection: false,
            }
        );
    }

    #[test]
    fn error_e04_quota_exceeded() {
        assert_eq!(
            WireErrorCode::from_code(4),
            Some(WireErrorCode::ClassA(CallError::QuotaExceeded))
        );
        let mut cfg = test_config();
        cfg.quotas.max_surfaces = 1;
        let mut neg = SessionNegotiator::new(cfg, SessionRole::APPLICATION);
        let _ = neg.handle_request(
            ObjectId::SESSION,
            Request::Hello {
                queued_before: 0,
                major: 0,
                session_version: 1,
            },
            0,
            0,
        );
        let _ = neg.handle_request(
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 0,
                new_id: ObjectId::new(2).unwrap(),
                version: 1,
            },
            0,
            0,
        );
        let out = neg.handle_request(
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 0,
                new_id: ObjectId::new(3).unwrap(),
                version: 1,
            },
            0,
            0,
        );
        assert_eq!(
            out,
            DispatchOutcome::Reply {
                event: Event::Reply {
                    status: ReplyStatus::Error(CallError::QuotaExceeded),
                    detail: QuotaKind::Surfaces.code(),
                },
                close_connection: false,
            }
        );
    }

    #[test]
    fn error_e05_invalid_argument() {
        assert_eq!(
            WireErrorCode::from_code(5),
            Some(WireErrorCode::ClassA(CallError::InvalidArgument))
        );
        let mut neg = established_app_session();
        let out = neg.handle_request(
            ObjectId::SESSION,
            Request::Bind {
                queued_before: 0,
                interface: InterfaceId::Buffer.number(),
                version: 1,
                new_id: ObjectId::new(2).unwrap(),
            },
            0,
            0,
        );
        assert_eq!(
            out,
            DispatchOutcome::Reply {
                event: Event::Reply {
                    status: ReplyStatus::Error(CallError::InvalidArgument),
                    detail: 0,
                },
                close_connection: false,
            }
        );
        // Non-CreateBuffer call with attached memory object => InvalidArgument(5)
        let out_mem = neg.handle_request(
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 0,
                new_id: ObjectId::new(2).unwrap(),
                version: 1,
            },
            1,
            4096,
        );
        assert_eq!(
            out_mem,
            DispatchOutcome::Reply {
                event: Event::Reply {
                    status: ReplyStatus::Error(CallError::InvalidArgument),
                    detail: 0,
                },
                close_connection: false,
            }
        );
    }

    #[test]
    fn error_e06_out_of_memory() {
        assert_eq!(
            WireErrorCode::from_code(6),
            Some(WireErrorCode::ClassA(CallError::OutOfMemory))
        );
        let mut neg = established_app_session();
        neg.set_force_oom(true);
        let out = neg.handle_request(
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 0,
                new_id: ObjectId::new(2).unwrap(),
                version: 1,
            },
            0,
            0,
        );
        assert_eq!(
            out,
            DispatchOutcome::Reply {
                event: Event::Reply {
                    status: ReplyStatus::Error(CallError::OutOfMemory),
                    detail: 0,
                },
                close_connection: false,
            }
        );
        assert_eq!(neg.phase(), SessionPhase::Established);
    }

    #[test]
    fn error_e07_truncated() {
        assert_eq!(
            WireErrorCode::from_code(64),
            Some(WireErrorCode::ClassB(ViolationReason::Truncated))
        );
        let mut neg = established_app_session();
        let out = neg.handle_raw_request(&[1, 0, 0, 0], 0, 0);
        assert!(matches!(
            out,
            DispatchOutcome::Violation(Event::Violation {
                reason: ViolationReason::Truncated,
                ..
            })
        ));
        assert_eq!(neg.phase(), SessionPhase::Closed);
    }

    #[test]
    fn error_e08_too_long() {
        assert_eq!(
            WireErrorCode::from_code(65),
            Some(WireErrorCode::ClassB(ViolationReason::TooLong))
        );
        let mut neg = established_app_session();
        let mut frame = [0u8; MAX_FRAME + 4];
        FrameHeader {
            object: 1,
            opcode: crate::messages::session_req::PONG,
            length: (MAX_FRAME + 4) as u16,
        }
        .write(&mut frame)
        .unwrap();
        let out = neg.handle_raw_request(&frame, 0, 0);
        assert!(matches!(
            out,
            DispatchOutcome::Violation(Event::Violation {
                reason: ViolationReason::TooLong,
                ..
            })
        ));
        assert_eq!(neg.phase(), SessionPhase::Closed);
    }

    #[test]
    fn error_e09_out_of_range() {
        assert_eq!(
            WireErrorCode::from_code(66),
            Some(WireErrorCode::ClassB(ViolationReason::OutOfRange))
        );
        let mut neg = established_app_session();
        let mut unaligned = [0u8; 10];
        FrameHeader {
            object: 1,
            opcode: crate::messages::session_req::PONG,
            length: 10,
        }
        .write(&mut unaligned)
        .unwrap();
        let out = neg.handle_raw_request(&unaligned, 0, 0);
        assert!(matches!(
            out,
            DispatchOutcome::Violation(Event::Violation {
                reason: ViolationReason::OutOfRange,
                ..
            })
        ));
        assert_eq!(neg.phase(), SessionPhase::Closed);
    }

    #[test]
    fn error_e10_unknown_operation() {
        assert_eq!(
            WireErrorCode::from_code(67),
            Some(WireErrorCode::ClassB(ViolationReason::UnknownOperation))
        );
        let mut neg = established_app_session();
        let mut frame = [0u8; 8];
        FrameHeader {
            object: 1,
            opcode: 200,
            length: 8,
        }
        .write(&mut frame)
        .unwrap();
        let out = neg.handle_raw_request(&frame, 0, 0);
        assert_eq!(
            out,
            DispatchOutcome::Violation(Event::Violation {
                reason: ViolationReason::UnknownOperation,
                opcode: 200,
                object: 1,
            })
        );
        assert_eq!(neg.phase(), SessionPhase::Closed);
    }

    #[test]
    fn error_e11_unknown_object() {
        assert_eq!(
            WireErrorCode::from_code(68),
            Some(WireErrorCode::ClassB(ViolationReason::UnknownObject))
        );
        let mut neg = established_app_session();
        let mut frame = [0u8; 8];
        FrameHeader {
            object: 77,
            opcode: 0,
            length: 8,
        }
        .write(&mut frame)
        .unwrap();
        let out = neg.handle_raw_request(&frame, 0, 0);
        assert_eq!(
            out,
            DispatchOutcome::Violation(Event::Violation {
                reason: ViolationReason::UnknownObject,
                opcode: 0,
                object: 77,
            })
        );
        assert_eq!(neg.phase(), SessionPhase::Closed);

        // Referenced body object ID that is not live => UnknownObject(68)
        let mut neg2 = established_app_session();
        let out2 = neg2.handle_request(
            ObjectId::SESSION,
            Request::CreateAppView {
                queued_before: 0,
                new_id: ObjectId::new(2).unwrap(),
                version: 1,
                surface: ObjectId::new(99).unwrap(),
            },
            0,
            0,
        );
        assert_eq!(
            out2,
            DispatchOutcome::Violation(Event::Violation {
                reason: ViolationReason::UnknownObject,
                opcode: crate::messages::session_req::CREATE_APP_VIEW,
                object: 1,
            })
        );
        assert_eq!(neg2.phase(), SessionPhase::Closed);
    }

    #[test]
    fn error_e12_wrong_kind() {
        assert_eq!(
            WireErrorCode::from_code(69),
            Some(WireErrorCode::ClassB(ViolationReason::WrongKind))
        );
        let mut neg = established_app_session();
        let surf = ObjectId::new(2).unwrap();
        let view = ObjectId::new(3).unwrap();
        let _ = neg.handle_request(
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 0,
                new_id: surf,
                version: 1,
            },
            0,
            0,
        );
        let _ = neg.handle_request(
            ObjectId::SESSION,
            Request::CreateAppView {
                queued_before: 0,
                new_id: view,
                version: 1,
                surface: surf,
            },
            0,
            0,
        );
        // Pass `surf` (a Surface) where `Commit` requires a `Buffer`.
        let mut frame = [0u8; MAX_FRAME];
        let len = encode_request(
            surf,
            &Request::SurfaceCommit {
                seq: 1,
                buffer: surf,
                damage: DamageRectList::new(),
            },
            &mut frame,
        )
        .unwrap();
        let out = neg.handle_raw_request(&frame[..len], 0, 0);
        assert_eq!(
            out,
            DispatchOutcome::Violation(Event::Violation {
                reason: ViolationReason::WrongKind,
                opcode: crate::messages::surface_req::COMMIT,
                object: surf.get(),
            })
        );
        assert_eq!(neg.phase(), SessionPhase::Closed);
    }

    #[test]
    fn error_e13_bad_new_id() {
        assert_eq!(
            WireErrorCode::from_code(70),
            Some(WireErrorCode::ClassB(ViolationReason::BadNewId))
        );
        let mut neg = established_app_session();
        let _ = neg.handle_request(
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 0,
                new_id: ObjectId::new(5).unwrap(),
                version: 1,
            },
            0,
            0,
        );
        // Non-increasing new_id (4 < 5) => BadNewId(70)
        let out = neg.handle_request(
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 0,
                new_id: ObjectId::new(4).unwrap(),
                version: 1,
            },
            0,
            0,
        );
        assert_eq!(
            out,
            DispatchOutcome::Violation(Event::Violation {
                reason: ViolationReason::BadNewId,
                opcode: crate::messages::session_req::CREATE_SURFACE,
                object: 1,
            })
        );
        assert_eq!(neg.phase(), SessionPhase::Closed);
    }

    #[test]
    fn error_e14_state_violation() {
        assert_eq!(
            WireErrorCode::from_code(71),
            Some(WireErrorCode::ClassB(ViolationReason::StateViolation))
        );
        let mut neg = established_app_session();
        // Second Hello after session is established => StateViolation(71)
        let out = neg.handle_request(
            ObjectId::SESSION,
            Request::Hello {
                queued_before: 0,
                major: 0,
                session_version: 1,
            },
            0,
            0,
        );
        assert_eq!(
            out,
            DispatchOutcome::Violation(Event::Violation {
                reason: ViolationReason::StateViolation,
                opcode: crate::messages::session_req::HELLO,
                object: 1,
            })
        );
        assert_eq!(neg.phase(), SessionPhase::Closed);
    }

    #[test]
    fn error_e15_buffer_fault() {
        assert_eq!(
            WireErrorCode::from_code(72),
            Some(WireErrorCode::ClassB(ViolationReason::BufferFault))
        );
        let mut neg = established_app_session();
        let buf_id = ObjectId::new(2).unwrap();
        let _ = neg.handle_request(
            ObjectId::SESSION,
            Request::CreateBuffer {
                queued_before: 0,
                new_id: buf_id,
                version: 1,
                width: 4,
                height: 4,
                stride: 16,
                format: PixelFormat::Rgba8Premul,
            },
            1,
            64,
        );
        let violation = neg.report_buffer_fault(buf_id);
        assert_eq!(
            violation,
            Event::Violation {
                reason: ViolationReason::BufferFault,
                opcode: crate::messages::surface_req::COMMIT,
                object: buf_id.get(),
            }
        );
        assert_eq!(neg.phase(), SessionPhase::Closed);
    }

    #[test]
    fn wire_error_table_excludes_non_wire_transport_codes() {
        assert_eq!(WireErrorCode::ALL.len(), 15);
        for code in 7..64 {
            assert_eq!(WireErrorCode::from_code(code), None);
        }
        for code in 73..=128 {
            assert_eq!(WireErrorCode::from_code(code), None);
        }
        // Verify ObjectTable decode integration works after CreateSurface
        let neg = established_app_session();
        let mut buf = [0u8; MAX_FRAME];
        let len = encode_request(
            ObjectId::SESSION,
            &Request::CreateSurface {
                queued_before: 0,
                new_id: ObjectId::new(2).unwrap(),
                version: 1,
            },
            &mut buf,
        )
        .unwrap();
        assert!(decode_request(&buf[..len], neg.object_table()).is_ok());
    }

    #[test]
    fn phase_and_memory_object_ordering_rules() {
        // Non-Hello request in Connected phase with attached memory object => StateViolation(71)
        let mut neg = SessionNegotiator::new(test_config(), SessionRole::APPLICATION);
        let out_bind = neg.handle_request(
            ObjectId::SESSION,
            Request::Bind {
                queued_before: 0,
                interface: InterfaceId::Seat.number(),
                version: 1,
                new_id: ObjectId::new(2).unwrap(),
            },
            1,
            4096,
        );
        assert_eq!(
            out_bind,
            DispatchOutcome::Violation(Event::Violation {
                reason: ViolationReason::StateViolation,
                opcode: crate::messages::session_req::BIND,
                object: ObjectId::SESSION.get(),
            })
        );
        assert_eq!(neg.phase(), SessionPhase::Closed);

        // Hello with major != PROTOCOL_MAJOR and attached memory object => VersionMismatch(1) & close
        let mut neg_ver = SessionNegotiator::new(test_config(), SessionRole::APPLICATION);
        let out_ver = neg_ver.handle_request(
            ObjectId::SESSION,
            Request::Hello {
                queued_before: 0,
                major: 1,
                session_version: 1,
            },
            1,
            4096,
        );
        assert_eq!(
            out_ver,
            DispatchOutcome::Reply {
                event: Event::Reply {
                    status: ReplyStatus::Error(CallError::VersionMismatch),
                    detail: u32::from(PROTOCOL_MAJOR),
                },
                close_connection: true,
            }
        );
        assert_eq!(neg_ver.phase(), SessionPhase::Closed);

        // Hello with major == PROTOCOL_MAJOR and attached memory object => InvalidArgument(5), stays Connected
        let mut neg_mem = SessionNegotiator::new(test_config(), SessionRole::APPLICATION);
        let out_hello_mem = neg_mem.handle_request(
            ObjectId::SESSION,
            Request::Hello {
                queued_before: 0,
                major: PROTOCOL_MAJOR,
                session_version: 1,
            },
            1,
            4096,
        );
        assert_eq!(
            out_hello_mem,
            DispatchOutcome::Reply {
                event: Event::Reply {
                    status: ReplyStatus::Error(CallError::InvalidArgument),
                    detail: 0,
                },
                close_connection: false,
            }
        );
        assert_eq!(neg_mem.phase(), SessionPhase::Connected);
        let out_hello_ok = neg_mem.handle_request(
            ObjectId::SESSION,
            Request::Hello {
                queued_before: 0,
                major: PROTOCOL_MAJOR,
                session_version: 1,
            },
            0,
            0,
        );
        assert!(matches!(out_hello_ok, DispatchOutcome::Welcome(_)));
        assert_eq!(neg_mem.phase(), SessionPhase::Established);

        // Hello with queued_before != 0 => StateViolation(71)
        let mut neg_qb = SessionNegotiator::new(test_config(), SessionRole::APPLICATION);
        let out_qb = neg_qb.handle_request(
            ObjectId::SESSION,
            Request::Hello {
                queued_before: 1,
                major: PROTOCOL_MAJOR,
                session_version: 1,
            },
            0,
            0,
        );
        assert_eq!(
            out_qb,
            DispatchOutcome::Violation(Event::Violation {
                reason: ViolationReason::StateViolation,
                opcode: crate::messages::session_req::HELLO,
                object: ObjectId::SESSION.get(),
            })
        );
        assert_eq!(neg_qb.phase(), SessionPhase::Closed);

        // Queued requests with attached_memory_objects != 0 => StateViolation(71), never Class A Reply
        let mut neg_q = established_app_session();
        let out_pong =
            neg_q.handle_request(ObjectId::SESSION, Request::Pong { serial: 1 }, 1, 4096);
        assert_eq!(
            out_pong,
            DispatchOutcome::Violation(Event::Violation {
                reason: ViolationReason::StateViolation,
                opcode: crate::messages::session_req::PONG,
                object: ObjectId::SESSION.get(),
            })
        );
        assert_eq!(neg_q.phase(), SessionPhase::Closed);

        let mut neg_destroy = established_app_session();
        let surf = ObjectId::new(2).unwrap();
        let _ = neg_destroy.handle_request(
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 0,
                new_id: surf,
                version: 1,
            },
            0,
            0,
        );
        let out_destroy = neg_destroy.handle_request(surf, Request::SurfaceDestroy, 1, 64);
        assert_eq!(
            out_destroy,
            DispatchOutcome::Violation(Event::Violation {
                reason: ViolationReason::StateViolation,
                opcode: crate::messages::surface_req::DESTROY,
                object: surf.get(),
            })
        );
        assert_eq!(neg_destroy.phase(), SessionPhase::Closed);
    }

    #[test]
    fn direct_handle_request_validates_target_object_kind_and_existence() {
        let mut neg = established_app_session();
        let surf = ObjectId::new(2).unwrap();
        let view = ObjectId::new(3).unwrap();
        let _ = neg.handle_request(
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 0,
                new_id: surf,
                version: 1,
            },
            0,
            0,
        );
        let _ = neg.handle_request(
            ObjectId::SESSION,
            Request::CreateAppView {
                queued_before: 0,
                new_id: view,
                version: 1,
                surface: surf,
            },
            0,
            0,
        );

        // Wrong kind: calling AppViewDestroy directly on Session object ID => WrongKind(69),
        // without removing Session or decrementing views_count.
        let out = neg.handle_request(ObjectId::SESSION, Request::AppViewDestroy, 0, 0);
        assert_eq!(
            out,
            DispatchOutcome::Violation(Event::Violation {
                reason: ViolationReason::WrongKind,
                opcode: crate::messages::app_view_req::DESTROY,
                object: ObjectId::SESSION.get(),
            })
        );
        assert_eq!(
            neg.object_table().get(ObjectId::SESSION),
            Some((InterfaceId::Session, 3))
        );
        assert_eq!(neg.phase(), SessionPhase::Closed);

        // Unknown target object => UnknownObject(68)
        let mut neg2 = established_app_session();
        let missing = ObjectId::new(42).unwrap();
        let out2 = neg2.handle_request(missing, Request::SeatDestroy, 0, 0);
        assert_eq!(
            out2,
            DispatchOutcome::Violation(Event::Violation {
                reason: ViolationReason::UnknownObject,
                opcode: crate::messages::seat_req::DESTROY,
                object: missing.get(),
            })
        );
    }

    #[test]
    fn seat_destroy_cascades_keyboard_and_surface_destroy_cascades_view() {
        let mut cfg = test_config();
        cfg.quotas.max_views = 1;
        let mut neg = SessionNegotiator::new(cfg, SessionRole::APPLICATION);
        let _ = neg.handle_request(
            ObjectId::SESSION,
            Request::Hello {
                queued_before: 0,
                major: 0,
                session_version: 1,
            },
            0,
            0,
        );
        let seat = ObjectId::new(2).unwrap();
        let kb = ObjectId::new(3).unwrap();
        let _ = neg.handle_request(
            ObjectId::SESSION,
            Request::Bind {
                queued_before: 0,
                interface: InterfaceId::Seat.number(),
                version: 1,
                new_id: seat,
            },
            0,
            0,
        );
        let _ = neg.handle_request(
            seat,
            Request::SeatGetKeyboard {
                queued_before: 0,
                new_id: kb,
                version: 1,
            },
            0,
            0,
        );
        assert_eq!(neg.object_table().get(kb), Some((InterfaceId::Keyboard, 1)));

        // Seat.Destroy removes Seat and cascades to Keyboard
        assert_eq!(
            neg.handle_request(seat, Request::SeatDestroy, 0, 0),
            DispatchOutcome::Accepted
        );
        assert_eq!(neg.object_table().get(seat), None);
        assert_eq!(neg.object_table().get(kb), None);

        // Subsequent frame targeting destroyed Keyboard yields UnknownObject(68)
        let mut neg_kb_check = neg;
        let mut kb_destroy_frame = [0u8; MAX_FRAME];
        let kb_len = encode_request(kb, &Request::KeyboardDestroy, &mut kb_destroy_frame).unwrap();
        assert_eq!(
            neg_kb_check.handle_raw_request(&kb_destroy_frame[..kb_len], 0, 0),
            DispatchOutcome::Violation(Event::Violation {
                reason: ViolationReason::UnknownObject,
                opcode: crate::messages::keyboard_req::DESTROY,
                object: kb.get(),
            })
        );

        // Surface.Destroy cascades to AppView and decrements views_count
        let s1 = ObjectId::new(4).unwrap();
        let v1 = ObjectId::new(5).unwrap();
        let s2 = ObjectId::new(6).unwrap();
        let v2 = ObjectId::new(7).unwrap();
        let _ = neg.handle_request(
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 1,
                new_id: s1,
                version: 1,
            },
            0,
            0,
        );
        let _ = neg.handle_request(
            ObjectId::SESSION,
            Request::CreateAppView {
                queued_before: 1,
                new_id: v1,
                version: 1,
                surface: s1,
            },
            0,
            0,
        );
        assert_eq!(
            neg.handle_request(s1, Request::SurfaceDestroy, 0, 0),
            DispatchOutcome::Accepted
        );
        assert_eq!(neg.object_table().get(s1), None);
        assert_eq!(neg.object_table().get(v1), None);

        // Creating another view succeeds because views_count was decremented back to 0
        let _ = neg.handle_request(
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 2,
                new_id: s2,
                version: 1,
            },
            0,
            0,
        );
        assert!(matches!(
            neg.handle_request(
                ObjectId::SESSION,
                Request::CreateAppView {
                    queued_before: 2,
                    new_id: v2,
                    version: 1,
                    surface: s2,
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
    }

    #[test]
    fn buffer_destroy_and_surface_commit_lifecycle_state_violations() {
        let mut neg = established_app_session();
        let surf = ObjectId::new(2).unwrap();
        let buf = ObjectId::new(3).unwrap();
        let view = ObjectId::new(4).unwrap();

        let _ = neg.handle_request(
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 0,
                new_id: surf,
                version: 1,
            },
            0,
            0,
        );
        let _ = neg.handle_request(
            ObjectId::SESSION,
            Request::CreateBuffer {
                queued_before: 0,
                new_id: buf,
                version: 1,
                width: 4,
                height: 4,
                stride: 16,
                format: PixelFormat::Rgba8Premul,
            },
            1,
            64,
        );

        // Commit on NoRole surface => StateViolation(71)
        let mut neg_no_role = neg;
        assert_eq!(
            neg_no_role.handle_request(
                surf,
                Request::SurfaceCommit {
                    seq: 1,
                    buffer: buf,
                    damage: DamageRectList::new(),
                },
                0,
                0,
            ),
            DispatchOutcome::Violation(Event::Violation {
                reason: ViolationReason::StateViolation,
                opcode: crate::messages::surface_req::COMMIT,
                object: surf.get(),
            })
        );

        let _ = neg.handle_request(
            ObjectId::SESSION,
            Request::CreateAppView {
                queued_before: 0,
                new_id: view,
                version: 1,
                surface: surf,
            },
            0,
            0,
        );
        assert_eq!(
            neg.handle_request(
                surf,
                Request::SurfaceCommit {
                    seq: 5,
                    buffer: buf,
                    damage: DamageRectList::new(),
                },
                0,
                0,
            ),
            DispatchOutcome::Accepted
        );

        // Buffer.Destroy while committed == true => StateViolation(71)
        let mut neg_busy_buf = neg;
        assert_eq!(
            neg_busy_buf.handle_request(buf, Request::BufferDestroy, 0, 0),
            DispatchOutcome::Violation(Event::Violation {
                reason: ViolationReason::StateViolation,
                opcode: crate::messages::buffer_req::DESTROY,
                object: buf.get(),
            })
        );

        // Release buffer, then test non-increasing commit seq => StateViolation(71)
        assert!(neg.release_buffer(buf));
        let mut neg_bad_seq = neg;
        assert_eq!(
            neg_bad_seq.handle_request(
                surf,
                Request::SurfaceCommit {
                    seq: 5,
                    buffer: buf,
                    damage: DamageRectList::new(),
                },
                0,
                0,
            ),
            DispatchOutcome::Violation(Event::Violation {
                reason: ViolationReason::StateViolation,
                opcode: crate::messages::surface_req::COMMIT,
                object: surf.get(),
            })
        );

        // Destroy buffer after release_buffer => Accepted
        let mut neg_destroy_ok = neg;
        assert_eq!(
            neg_destroy_ok.handle_request(buf, Request::BufferDestroy, 0, 0),
            DispatchOutcome::Accepted
        );
        assert_eq!(neg_destroy_ok.object_table().get(buf), None);

        // AppView.Destroy puts surface into RoleLost; subsequent Commit => StateViolation(71)
        assert_eq!(
            neg.handle_request(view, Request::AppViewDestroy, 0, 0),
            DispatchOutcome::Accepted
        );
        assert_eq!(
            neg.handle_request(
                surf,
                Request::SurfaceCommit {
                    seq: 6,
                    buffer: buf,
                    damage: DamageRectList::new(),
                },
                0,
                0,
            ),
            DispatchOutcome::Violation(Event::Violation {
                reason: ViolationReason::StateViolation,
                opcode: crate::messages::surface_req::COMMIT,
                object: surf.get(),
            })
        );
    }

    #[test]
    fn quota_exceeded_reports_views_buffers_and_buffer_bytes_kinds() {
        // Views quota (2)
        let mut cfg_v = test_config();
        cfg_v.quotas.max_views = 1;
        let mut neg_v = SessionNegotiator::new(cfg_v, SessionRole::APPLICATION);
        let _ = neg_v.handle_request(
            ObjectId::SESSION,
            Request::Hello {
                queued_before: 0,
                major: 0,
                session_version: 1,
            },
            0,
            0,
        );
        let s1 = ObjectId::new(2).unwrap();
        let s2 = ObjectId::new(4).unwrap();
        let _ = neg_v.handle_request(
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 0,
                new_id: s1,
                version: 1,
            },
            0,
            0,
        );
        let _ = neg_v.handle_request(
            ObjectId::SESSION,
            Request::CreateAppView {
                queued_before: 0,
                new_id: ObjectId::new(3).unwrap(),
                version: 1,
                surface: s1,
            },
            0,
            0,
        );
        let _ = neg_v.handle_request(
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 0,
                new_id: s2,
                version: 1,
            },
            0,
            0,
        );
        assert_eq!(
            neg_v.handle_request(
                ObjectId::SESSION,
                Request::CreateAppView {
                    queued_before: 0,
                    new_id: ObjectId::new(5).unwrap(),
                    version: 1,
                    surface: s2,
                },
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

        // Buffers quota (3)
        let mut cfg_b = test_config();
        cfg_b.quotas.max_buffers = 1;
        let mut neg_b = SessionNegotiator::new(cfg_b, SessionRole::APPLICATION);
        let _ = neg_b.handle_request(
            ObjectId::SESSION,
            Request::Hello {
                queued_before: 0,
                major: 0,
                session_version: 1,
            },
            0,
            0,
        );
        let _ = neg_b.handle_request(
            ObjectId::SESSION,
            Request::CreateBuffer {
                queued_before: 0,
                new_id: ObjectId::new(2).unwrap(),
                version: 1,
                width: 4,
                height: 4,
                stride: 16,
                format: PixelFormat::Rgba8Premul,
            },
            1,
            64,
        );
        assert_eq!(
            neg_b.handle_request(
                ObjectId::SESSION,
                Request::CreateBuffer {
                    queued_before: 0,
                    new_id: ObjectId::new(3).unwrap(),
                    version: 1,
                    width: 4,
                    height: 4,
                    stride: 16,
                    format: PixelFormat::Rgba8Premul,
                },
                1,
                64,
            ),
            DispatchOutcome::Reply {
                event: Event::Reply {
                    status: ReplyStatus::Error(CallError::QuotaExceeded),
                    detail: QuotaKind::Buffers.code(),
                },
                close_connection: false,
            }
        );

        // BufferBytes quota (4)
        let mut cfg_bytes = test_config();
        cfg_bytes.quotas.max_buffer_bytes = 64;
        let mut neg_bytes = SessionNegotiator::new(cfg_bytes, SessionRole::APPLICATION);
        let _ = neg_bytes.handle_request(
            ObjectId::SESSION,
            Request::Hello {
                queued_before: 0,
                major: 0,
                session_version: 1,
            },
            0,
            0,
        );
        assert_eq!(
            neg_bytes.handle_request(
                ObjectId::SESSION,
                Request::CreateBuffer {
                    queued_before: 0,
                    new_id: ObjectId::new(2).unwrap(),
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
                    status: ReplyStatus::Error(CallError::QuotaExceeded),
                    detail: QuotaKind::BufferBytes.code(),
                },
                close_connection: false,
            }
        );
    }

    #[test]
    fn bind_and_create_call_version_bounds_and_interface_checks() {
        // Bind(Buffer, version=99) => Unsupported(2) even though Buffer is non-bindable
        let mut neg = established_app_session();
        assert_eq!(
            neg.handle_request(
                ObjectId::SESSION,
                Request::Bind {
                    queued_before: 0,
                    interface: InterfaceId::Buffer.number(),
                    version: 99,
                    new_id: ObjectId::new(2).unwrap(),
                },
                0,
                0,
            ),
            DispatchOutcome::Reply {
                event: Event::Reply {
                    status: ReplyStatus::Error(CallError::Unsupported),
                    detail: u32::from(InterfaceId::Buffer.number()),
                },
                close_connection: false,
            }
        );

        // Unoffered Buffer (max == 0) => Unsupported(2) rather than InvalidArgument(5)
        let mut cfg_unoffered = test_config();
        cfg_unoffered.max_versions[1] = 0;
        let mut neg_unoffered = SessionNegotiator::new(cfg_unoffered, SessionRole::APPLICATION);
        let _ = neg_unoffered.handle_request(
            ObjectId::SESSION,
            Request::Hello {
                queued_before: 0,
                major: 0,
                session_version: 1,
            },
            0,
            0,
        );
        assert_eq!(
            neg_unoffered.handle_request(
                ObjectId::SESSION,
                Request::Bind {
                    queued_before: 0,
                    interface: InterfaceId::Buffer.number(),
                    version: 1,
                    new_id: ObjectId::new(2).unwrap(),
                },
                0,
                0,
            ),
            DispatchOutcome::Reply {
                event: Event::Reply {
                    status: ReplyStatus::Error(CallError::Unsupported),
                    detail: u32::from(InterfaceId::Buffer.number()),
                },
                close_connection: false,
            }
        );

        // Bind(0, ...) direct call => OutOfRange(66)
        let mut neg_zero_iface = established_app_session();
        assert_eq!(
            neg_zero_iface.handle_request(
                ObjectId::SESSION,
                Request::Bind {
                    queued_before: 0,
                    interface: 0,
                    version: 1,
                    new_id: ObjectId::new(2).unwrap(),
                },
                0,
                0,
            ),
            DispatchOutcome::Violation(Event::Violation {
                reason: ViolationReason::OutOfRange,
                opcode: crate::messages::session_req::BIND,
                object: ObjectId::SESSION.get(),
            })
        );

        // CreateBuffer / CreateSurface / CreateAppView / SeatGetKeyboard:
        // version > max => Unsupported(2), version == 0 => OutOfRange(66)
        let surf = ObjectId::new(2).unwrap();
        let _ = neg.handle_request(
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 0,
                new_id: surf,
                version: 1,
            },
            0,
            0,
        );
        let seat = ObjectId::new(3).unwrap();
        let _ = neg.handle_request(
            ObjectId::SESSION,
            Request::Bind {
                queued_before: 0,
                interface: InterfaceId::Seat.number(),
                version: 1,
                new_id: seat,
            },
            0,
            0,
        );

        assert_eq!(
            neg.handle_request(
                ObjectId::SESSION,
                Request::CreateBuffer {
                    queued_before: 0,
                    new_id: ObjectId::new(4).unwrap(),
                    version: 99,
                    width: 4,
                    height: 4,
                    stride: 16,
                    format: PixelFormat::Rgba8Premul,
                },
                1,
                64,
            ),
            DispatchOutcome::Reply {
                event: Event::Reply {
                    status: ReplyStatus::Error(CallError::Unsupported),
                    detail: u32::from(InterfaceId::Buffer.number()),
                },
                close_connection: false,
            }
        );
        assert_eq!(
            neg.handle_request(
                ObjectId::SESSION,
                Request::CreateSurface {
                    queued_before: 0,
                    new_id: ObjectId::new(4).unwrap(),
                    version: 99,
                },
                0,
                0,
            ),
            DispatchOutcome::Reply {
                event: Event::Reply {
                    status: ReplyStatus::Error(CallError::Unsupported),
                    detail: u32::from(InterfaceId::Surface.number()),
                },
                close_connection: false,
            }
        );
        assert_eq!(
            neg.handle_request(
                ObjectId::SESSION,
                Request::CreateAppView {
                    queued_before: 0,
                    new_id: ObjectId::new(4).unwrap(),
                    version: 99,
                    surface: surf,
                },
                0,
                0,
            ),
            DispatchOutcome::Reply {
                event: Event::Reply {
                    status: ReplyStatus::Error(CallError::Unsupported),
                    detail: u32::from(InterfaceId::AppView.number()),
                },
                close_connection: false,
            }
        );
        assert_eq!(
            neg.handle_request(
                seat,
                Request::SeatGetKeyboard {
                    queued_before: 0,
                    new_id: ObjectId::new(4).unwrap(),
                    version: 99,
                },
                0,
                0,
            ),
            DispatchOutcome::Reply {
                event: Event::Reply {
                    status: ReplyStatus::Error(CallError::Unsupported),
                    detail: u32::from(InterfaceId::Keyboard.number()),
                },
                close_connection: false,
            }
        );

        for (target, req) in [
            (
                ObjectId::SESSION,
                Request::CreateBuffer {
                    queued_before: 0,
                    new_id: ObjectId::new(4).unwrap(),
                    version: 0,
                    width: 4,
                    height: 4,
                    stride: 16,
                    format: PixelFormat::Rgba8Premul,
                },
            ),
            (
                ObjectId::SESSION,
                Request::CreateSurface {
                    queued_before: 0,
                    new_id: ObjectId::new(4).unwrap(),
                    version: 0,
                },
            ),
            (
                ObjectId::SESSION,
                Request::CreateAppView {
                    queued_before: 0,
                    new_id: ObjectId::new(4).unwrap(),
                    version: 0,
                    surface: surf,
                },
            ),
            (
                seat,
                Request::SeatGetKeyboard {
                    queued_before: 0,
                    new_id: ObjectId::new(4).unwrap(),
                    version: 0,
                },
            ),
        ] {
            let mut neg_v0 = neg;
            let attached = usize::from(matches!(req, Request::CreateBuffer { .. }));
            let bytes = attached * 64;
            assert_eq!(
                neg_v0.handle_request(target, req, attached, bytes),
                DispatchOutcome::Violation(Event::Violation {
                    reason: ViolationReason::OutOfRange,
                    opcode: req.opcode(),
                    object: target.get(),
                })
            );
        }
    }
}
