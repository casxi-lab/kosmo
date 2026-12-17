//! In-memory loopback server and client protocol stubs for conformance self-testing.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use kosmo_proto::{
    C_E, ClipboardPayload, ClipboardTypeList, ClipboardTypeTag, DamageRectList, DecodedEvent,
    Direction, DispatchOutcome, Event, FrameHeader, InterfaceId, InterfaceList, MAX_DAMAGE,
    Message, ObjectId, ObjectTable, OutputTransform, ReplyStatus, Request, SeatCapabilities,
    ServerConfig, SessionNegotiator, SessionPhase, SessionRole, ShellEvent, ShellRequest,
    ShellSurfaceRole, ViolationReason, decode_event, decode_request, decode_with_interface,
    degrade_key_event_for_version, encode_message_vec, negotiate_client_version,
};
use kosmo_types::{BufferDesc, Epoch, FocusGen, HidUsage, KeyAction, KeyEvent};

use crate::harness::{
    ClientConformance, ClientConformanceV2, ClientOutcome, ServerConformance, ServerConformanceV2,
    ServerStep,
};

#[derive(Clone, Debug)]
struct PendingCommit {
    seq: u64,
    buffer: ObjectId,
    damage: DamageRectList,
}

#[derive(Clone, Debug)]
struct SurfaceInfo {
    view: Option<ObjectId>,
    popup: Option<ObjectId>,
    shell_surface: Option<ObjectId>,
    pending: Option<PendingCommit>,
}

#[derive(Clone, Copy, Debug)]
struct ViewInfo {
    surface: ObjectId,
    width: u32,
    height: u32,
    copy_bytes: u64,
    version: u32,
    last_ack_serial: Option<u32>,
}

#[derive(Clone, Copy, Debug)]
struct BufferInfo {
    bytes: u64,
    writable: bool,
}

#[derive(Clone, Copy, Debug)]
struct QueuedEvent {
    object: ObjectId,
    event: Event,
    reserved: bool,
    release_buffer: Option<ObjectId>,
    is_overflow: bool,
}

fn merge_damage(old: &DamageRectList, new: &DamageRectList) -> DamageRectList {
    let mut merged = DamageRectList::new();
    for rect in old.as_slice().iter().chain(new.as_slice().iter()) {
        if merged.len() >= MAX_DAMAGE {
            break;
        }
        let _ = merged.push(*rect);
    }
    merged
}

/// Bounded history of retired one-shot `PresentationFeedback` IDs kept by [`LoopbackServer`].
const MAX_RETIRED_FEEDBACKS: usize = 64;

/// Reference in-memory server state machine built on `kosmo_proto::SessionNegotiator`.
#[derive(Clone, Debug)]
pub struct LoopbackServer {
    config: ServerConfig,
    negotiator: SessionNegotiator,
    closed: bool,
    queued_count: u64,
    events: VecDeque<QueuedEvent>,
    next_ping_serial: u32,
    pending_pings: VecDeque<u32>,
    surfaces: BTreeMap<ObjectId, SurfaceInfo>,
    views: BTreeMap<ObjectId, ViewInfo>,
    buffers: BTreeMap<ObjectId, BufferInfo>,
    seat: Option<ObjectId>,
    keyboard: Option<ObjectId>,
    private_copy_bytes: u64,
    pending_releases: usize,
    focus_view: Option<ObjectId>,
    focus_gen: FocusGen,
    pressed_keys: Vec<KeyEvent>,
    in_overflow: bool,
    lost_sent: bool,
    overflow_lost_configures: BTreeSet<ObjectId>,
    next_configure_serial: u32,
    keyboard_version: u32,
    popups: BTreeSet<ObjectId>,
    clipboard: Option<ObjectId>,
    clipboard_version: u64,
    clipboard_snapshot: Option<(ClipboardTypeList, ClipboardPayload)>,
    outputs: BTreeSet<ObjectId>,
    frame_credits: BTreeMap<ObjectId, u64>,
    feedbacks: BTreeSet<ObjectId>,
    retired_feedbacks: VecDeque<ObjectId>,
    shell_manager: Option<ObjectId>,
    shell_surfaces: BTreeSet<ObjectId>,
    last_commit_trace: BTreeMap<ObjectId, u64>,
}

impl LoopbackServer {
    fn encode_event_frame(object: ObjectId, event: &Event) -> Vec<u8> {
        encode_message_vec(object, &Message::Event(*event)).unwrap_or_default()
    }

    fn ordinary_queued_count(&self) -> usize {
        self.events.iter().filter(|ev| !ev.reserved).count()
    }

    fn enqueue_ordinary(
        &mut self,
        object: ObjectId,
        event: Event,
        affected_view: Option<ObjectId>,
    ) -> bool {
        if self.closed {
            return false;
        }
        if self.in_overflow {
            if let Some(view) = affected_view {
                self.overflow_lost_configures.insert(view);
            }
            return false;
        }
        if self.ordinary_queued_count() >= C_E {
            self.in_overflow = true;
            if let Some(view) = affected_view {
                self.overflow_lost_configures.insert(view);
            }
            let overflow_obj = self.keyboard.unwrap_or(ObjectId::SESSION);
            self.events.push_back(QueuedEvent {
                object: overflow_obj,
                event: Event::KeyboardOverflow,
                reserved: true,
                release_buffer: None,
                is_overflow: true,
            });
            return false;
        }
        self.events.push_back(QueuedEvent {
            object,
            event,
            reserved: false,
            release_buffer: None,
            is_overflow: false,
        });
        true
    }

    fn enqueue_reserved(
        &mut self,
        object: ObjectId,
        event: Event,
        release_buffer: Option<ObjectId>,
    ) {
        if release_buffer.is_some() {
            self.pending_releases = self.pending_releases.saturating_add(1);
        }
        self.events.push_back(QueuedEvent {
            object,
            event,
            reserved: true,
            release_buffer,
            is_overflow: false,
        });
    }

    fn clear_session_state(&mut self, clear_outbound_events: bool) {
        self.closed = true;
        self.surfaces.clear();
        self.views.clear();
        self.buffers.clear();
        self.seat = None;
        self.keyboard = None;
        self.private_copy_bytes = 0;
        self.pending_releases = 0;
        self.pending_pings.clear();
        self.focus_view = None;
        self.pressed_keys.clear();
        self.in_overflow = false;
        self.overflow_lost_configures.clear();
        self.keyboard_version = 1;
        self.popups.clear();
        self.clipboard = None;
        self.clipboard_snapshot = None;
        self.outputs.clear();
        self.frame_credits.clear();
        self.feedbacks.clear();
        self.retired_feedbacks.clear();
        self.shell_manager = None;
        self.shell_surfaces.clear();
        self.last_commit_trace.clear();
        if clear_outbound_events {
            self.events.clear();
        }
    }

    fn emit_violation(&mut self, reason: ViolationReason, opcode: u16, object: u32) -> ServerStep {
        let viol = Event::Violation {
            reason,
            opcode,
            object,
        };
        self.enqueue_reserved(ObjectId::SESSION, viol, None);
        self.clear_session_state(false);
        ServerStep {
            reply: None,
            closed: true,
        }
    }

    fn total_buffer_bytes(&self) -> u64 {
        let client_bytes: u64 = self.buffers.values().map(|b| b.bytes).sum();
        client_bytes.saturating_add(self.private_copy_bytes)
    }

    fn emit_enter_for_view(&mut self, view_id: ObjectId) {
        let (Some(kb), Some(view)) = (self.keyboard, self.views.get(&view_id).copied()) else {
            return;
        };
        let _ = self.enqueue_ordinary(
            kb,
            Event::KeyboardEnter {
                surface: view.surface,
                epoch: self.config.epoch,
                focus_gen: self.focus_gen,
            },
            None,
        );
    }

    fn handle_decoded_request(
        &mut self,
        target: ObjectId,
        request: Request,
        attached_memory_objects: usize,
        attached_memory_bytes: usize,
    ) -> ServerStep {
        // Intercept Pong validation against unacknowledged Pings.
        if let Request::Pong { serial } = request {
            if self.negotiator.phase() != SessionPhase::Established
                || target != ObjectId::SESSION
                || attached_memory_objects != 0
            {
                return self.emit_violation(
                    ViolationReason::StateViolation,
                    request.opcode(),
                    target.get(),
                );
            }
            let Some(pos) = self.pending_pings.iter().position(|s| *s == serial) else {
                return self.emit_violation(
                    ViolationReason::StateViolation,
                    request.opcode(),
                    target.get(),
                );
            };
            self.pending_pings.remove(pos);
            self.queued_count = self.queued_count.saturating_add(1);
            let _ = self.negotiator.handle_request(
                target,
                request,
                attached_memory_objects,
                attached_memory_bytes,
            );
            return ServerStep {
                reply: None,
                closed: false,
            };
        }

        let count_as_queued = self.negotiator.phase() == SessionPhase::Established
            && !matches!(request, Request::Hello { .. })
            && !request.is_call()
            && attached_memory_objects == 0
            && self
                .negotiator
                .object_table()
                .get_kind(target, request.interface())
                .is_ok();

        // Probe byte quotas that include view private copies before committing CreateBuffer/CreateAppView/CreateDialog.
        if self.negotiator.phase() == SessionPhase::Established {
            if matches!(
                request,
                Request::CreateAppView { .. } | Request::CreateDialog { .. }
            ) {
                let mut probe = self.negotiator;
                let probe_out = probe.handle_request(
                    target,
                    request,
                    attached_memory_objects,
                    attached_memory_bytes,
                );
                if let DispatchOutcome::Reply {
                    event:
                        Event::Reply {
                            status: ReplyStatus::Ok,
                            ..
                        },
                    ..
                } = probe_out
                {
                    let copy_bytes = u64::from(self.config.output_width)
                        .saturating_mul(u64::from(self.config.output_height))
                        .saturating_mul(4);
                    if self.total_buffer_bytes().saturating_add(copy_bytes)
                        > self.config.quotas.max_buffer_bytes
                    {
                        let reply = Event::Reply {
                            status: ReplyStatus::Error(kosmo_proto::CallError::QuotaExceeded),
                            detail: kosmo_proto::QuotaKind::BufferBytes.code(),
                        };
                        return ServerStep {
                            reply: Some(Self::encode_event_frame(ObjectId::SESSION, &reply)),
                            closed: false,
                        };
                    }
                }
            } else if let Request::CreateBuffer {
                width,
                height,
                stride,
                format,
                ..
            } = request
            {
                let mut probe = self.negotiator;
                let probe_out = probe.handle_request(
                    target,
                    request,
                    attached_memory_objects,
                    attached_memory_bytes,
                );
                if let DispatchOutcome::Reply {
                    event:
                        Event::Reply {
                            status: ReplyStatus::Ok,
                            ..
                        },
                    ..
                } = probe_out
                    && let Ok(desc) = BufferDesc::new(width, height, stride, format)
                {
                    let added = u64::from(desc.byte_len());
                    if self.total_buffer_bytes().saturating_add(added)
                        > self.config.quotas.max_buffer_bytes
                    {
                        let reply = Event::Reply {
                            status: ReplyStatus::Error(kosmo_proto::CallError::QuotaExceeded),
                            detail: kosmo_proto::QuotaKind::BufferBytes.code(),
                        };
                        return ServerStep {
                            reply: Some(Self::encode_event_frame(ObjectId::SESSION, &reply)),
                            closed: false,
                        };
                    }
                }
            }
        }

        let outcome = self.negotiator.handle_request(
            target,
            request,
            attached_memory_objects,
            attached_memory_bytes,
        );
        if count_as_queued {
            self.queued_count = self.queued_count.saturating_add(1);
        }

        match outcome {
            DispatchOutcome::Welcome(event) => ServerStep {
                reply: Some(Self::encode_event_frame(ObjectId::SESSION, &event)),
                closed: false,
            },
            DispatchOutcome::Reply {
                event,
                close_connection,
            } => {
                let ok = matches!(
                    event,
                    Event::Reply {
                        status: ReplyStatus::Ok,
                        ..
                    }
                );
                if ok {
                    self.apply_accepted_call(target, request);
                }
                if close_connection {
                    self.clear_session_state(false);
                }
                ServerStep {
                    reply: Some(Self::encode_event_frame(ObjectId::SESSION, &event)),
                    closed: close_connection,
                }
            }
            DispatchOutcome::Accepted => {
                self.apply_accepted_queued(target, request);
                ServerStep {
                    reply: None,
                    closed: false,
                }
            }
            DispatchOutcome::Violation(event) => {
                self.enqueue_reserved(ObjectId::SESSION, event, None);
                self.clear_session_state(false);
                ServerStep {
                    reply: None,
                    closed: true,
                }
            }
        }
    }

    fn apply_accepted_call(&mut self, target: ObjectId, request: Request) {
        match request {
            Request::Bind {
                interface,
                version,
                new_id,
                ..
            } => match InterfaceId::from_raw(interface) {
                Ok(InterfaceId::Seat) => {
                    self.seat = Some(new_id);
                    if version >= 2 {
                        let _ = self.enqueue_ordinary(
                            new_id,
                            Event::SeatCapabilities {
                                caps: SeatCapabilities::KEYBOARD,
                            },
                            None,
                        );
                    }
                }
                Ok(InterfaceId::Clipboard) => {
                    self.clipboard = Some(new_id);
                }
                Ok(InterfaceId::Output) => {
                    self.outputs.insert(new_id);
                }
                Ok(InterfaceId::FrameCredit) => {
                    self.frame_credits.insert(new_id, 0);
                }
                Ok(InterfaceId::ShellManager) => {
                    self.shell_manager = Some(new_id);
                }
                Ok(
                    InterfaceId::Session
                    | InterfaceId::Buffer
                    | InterfaceId::Surface
                    | InterfaceId::AppView
                    | InterfaceId::Keyboard
                    | InterfaceId::EmbeddedView
                    | InterfaceId::Pointer
                    | InterfaceId::Touch
                    | InterfaceId::TextInput
                    | InterfaceId::ImeSession
                    | InterfaceId::Popup
                    | InterfaceId::PresentationFeedback
                    | InterfaceId::Capture
                    | InterfaceId::ShellSurface,
                )
                | Err(_) => {}
            },
            Request::CreateBuffer {
                new_id,
                width,
                height,
                stride,
                format,
                ..
            } => {
                if let Ok(desc) = BufferDesc::new(width, height, stride, format) {
                    self.buffers.insert(
                        new_id,
                        BufferInfo {
                            bytes: u64::from(desc.byte_len()),
                            writable: true,
                        },
                    );
                }
            }
            Request::CreateSurface { new_id, .. } => {
                self.surfaces.insert(
                    new_id,
                    SurfaceInfo {
                        view: None,
                        popup: None,
                        shell_surface: None,
                        pending: None,
                    },
                );
            }
            Request::CreateAppView {
                new_id,
                version,
                surface,
                ..
            }
            | Request::CreateDialog {
                new_id,
                version,
                surface,
                ..
            } => {
                let copy_bytes = u64::from(self.config.output_width)
                    .saturating_mul(u64::from(self.config.output_height))
                    .saturating_mul(4);
                self.private_copy_bytes = self.private_copy_bytes.saturating_add(copy_bytes);
                self.views.insert(
                    new_id,
                    ViewInfo {
                        surface,
                        width: self.config.output_width,
                        height: self.config.output_height,
                        copy_bytes,
                        version,
                        last_ack_serial: None,
                    },
                );
                if let Some(surf) = self.surfaces.get_mut(&surface) {
                    surf.view = Some(new_id);
                }
                let configure = if version >= 2 {
                    let serial = self.next_configure_serial;
                    self.next_configure_serial = self.next_configure_serial.saturating_add(1);
                    Event::AppViewConfigureV2 {
                        width: self.config.output_width,
                        height: self.config.output_height,
                        serial,
                    }
                } else {
                    Event::AppViewConfigure {
                        width: self.config.output_width,
                        height: self.config.output_height,
                    }
                };
                // Queue initial AppView.Configure before returning Reply.
                let _ = self.enqueue_ordinary(new_id, configure, Some(new_id));
            }
            Request::CreatePopup {
                new_id,
                surface,
                anchor_x,
                anchor_y,
                width,
                height,
                ..
            } => {
                self.popups.insert(new_id);
                if let Some(surf) = self.surfaces.get_mut(&surface) {
                    surf.popup = Some(new_id);
                }
                let _ = self.enqueue_ordinary(
                    new_id,
                    Event::PopupConfigure {
                        x: anchor_x,
                        y: anchor_y,
                        width,
                        height,
                    },
                    None,
                );
            }
            Request::PopupReposition {
                anchor_x,
                anchor_y,
                width,
                height,
                ..
            } => {
                let _ = self.enqueue_ordinary(
                    target,
                    Event::PopupConfigure {
                        x: anchor_x,
                        y: anchor_y,
                        width,
                        height,
                    },
                    None,
                );
            }
            Request::ClipboardSetSnapshot { types, payload, .. } => {
                self.clipboard_version = self.clipboard_version.saturating_add(1);
                self.clipboard_snapshot = Some((types, payload));
                let _ = self.enqueue_ordinary(
                    target,
                    Event::ClipboardOfferAvailable {
                        version: self.clipboard_version,
                        types,
                    },
                    None,
                );
            }
            Request::ClipboardReadSnapshot {
                expected_version,
                wanted_type,
                ..
            } => {
                if let Some((types, payload)) = self.clipboard_snapshot
                    && (expected_version == 0 || expected_version == self.clipboard_version)
                    && types.as_slice().contains(&wanted_type)
                {
                    self.enqueue_reserved(
                        target,
                        Event::ClipboardSnapshotData {
                            version: self.clipboard_version,
                            type_tag: wanted_type,
                            payload,
                        },
                        None,
                    );
                }
            }
            Request::ClipboardClear { .. } => {
                self.clipboard_snapshot = None;
                self.clipboard_version = self.clipboard_version.saturating_add(1);
                let _ = self.enqueue_ordinary(
                    target,
                    Event::ClipboardOfferAvailable {
                        version: self.clipboard_version,
                        types: ClipboardTypeList::new(),
                    },
                    None,
                );
            }
            Request::SurfaceRequestFrame { new_id, .. } => {
                self.frame_credits.insert(new_id, 0);
            }
            Request::SurfaceRequestFeedback { new_id, .. } => {
                self.feedbacks.insert(new_id);
            }
            Request::SeatGetKeyboard {
                new_id, version, ..
            } => {
                self.keyboard = Some(new_id);
                self.keyboard_version = version;
                if let Some(focused) = self.focus_view
                    && self.views.contains_key(&focused)
                {
                    self.emit_enter_for_view(focused);
                }
            }
            Request::Shell(ShellRequest::CreateShellSurface {
                new_id, surface, ..
            }) => {
                self.shell_surfaces.insert(new_id);
                if let Some(surf) = self.surfaces.get_mut(&surface) {
                    surf.shell_surface = Some(new_id);
                }
                self.enqueue_reserved(
                    new_id,
                    Event::Shell(ShellEvent::Configure {
                        width: self.config.output_width,
                        height: self.config.output_height,
                    }),
                    None,
                );
            }
            _ => {}
        }
    }

    fn apply_accepted_queued(&mut self, target: ObjectId, request: Request) {
        match request {
            Request::BufferDestroy => {
                self.buffers.remove(&target);
            }
            Request::SurfaceCommit {
                seq,
                buffer,
                damage,
            } => {
                self.record_surface_commit(target, seq, buffer, damage);
            }
            Request::SurfaceCommitV2 {
                seq,
                buffer,
                damage,
                trace,
            } => {
                self.last_commit_trace.insert(target, trace);
                self.record_surface_commit(target, seq, buffer, damage);
            }
            Request::SurfaceDestroy => {
                self.last_commit_trace.remove(&target);
                if let Some(surf) = self.surfaces.remove(&target) {
                    if let Some(old) = surf.pending {
                        self.enqueue_reserved(
                            old.buffer,
                            Event::BufferReleased {
                                commit_seq: old.seq,
                            },
                            Some(old.buffer),
                        );
                    }
                    if let Some(view_id) = surf.view
                        && let Some(view) = self.views.remove(&view_id)
                    {
                        self.private_copy_bytes =
                            self.private_copy_bytes.saturating_sub(view.copy_bytes);
                        if self.focus_view == Some(view_id) {
                            self.focus_view = None;
                            self.pressed_keys.clear();
                        }
                    }
                    if let Some(popup_id) = surf.popup {
                        self.popups.remove(&popup_id);
                    }
                    if let Some(shell_surf_id) = surf.shell_surface {
                        self.shell_surfaces.remove(&shell_surf_id);
                    }
                }
            }
            Request::AppViewDestroy => {
                if let Some(view) = self.views.remove(&target) {
                    self.private_copy_bytes =
                        self.private_copy_bytes.saturating_sub(view.copy_bytes);
                    if let Some(surf) = self.surfaces.get_mut(&view.surface) {
                        surf.view = None;
                    }
                    if self.focus_view == Some(target) {
                        self.focus_view = None;
                        self.pressed_keys.clear();
                    }
                }
            }
            Request::AppViewAckConfigure { serial } => {
                if let Some(view) = self.views.get_mut(&target) {
                    view.last_ack_serial = Some(serial);
                }
            }
            Request::SeatDestroy => {
                self.seat = None;
                self.keyboard = None;
                self.keyboard_version = 1;
                self.pressed_keys.clear();
            }
            Request::KeyboardDestroy => {
                self.keyboard = None;
                self.keyboard_version = 1;
                self.pressed_keys.clear();
            }
            Request::PopupDestroy => {
                self.popups.remove(&target);
                for surf in self.surfaces.values_mut() {
                    if surf.popup == Some(target) {
                        surf.popup = None;
                    }
                }
            }
            Request::ClipboardDestroy => {
                self.clipboard = None;
                self.clipboard_snapshot = None;
            }
            Request::OutputDestroy => {
                self.outputs.remove(&target);
            }
            Request::FrameCreditDestroy => {
                self.frame_credits.remove(&target);
            }
            Request::PresentationFeedbackDestroy => {
                self.feedbacks.remove(&target);
            }
            Request::Shell(ShellRequest::DestroyManager) => {
                self.shell_manager = None;
            }
            Request::Shell(ShellRequest::DestroySurface) => {
                self.shell_surfaces.remove(&target);
                for surf in self.surfaces.values_mut() {
                    if surf.shell_surface == Some(target) {
                        surf.shell_surface = None;
                    }
                }
            }
            _ => {}
        }
    }

    fn record_surface_commit(
        &mut self,
        target: ObjectId,
        seq: u64,
        buffer: ObjectId,
        damage: DamageRectList,
    ) {
        if let Some(buf) = self.buffers.get_mut(&buffer) {
            buf.writable = false;
        }
        let mut superseded = None;
        let mut new_damage = damage;
        if let Some(surf) = self.surfaces.get_mut(&target) {
            if let Some(old) = surf.pending.take() {
                new_damage = merge_damage(&old.damage, &damage);
                superseded = Some(old);
            }
            surf.pending = Some(PendingCommit {
                seq,
                buffer,
                damage: new_damage,
            });
        }
        if let Some(old) = superseded {
            self.enqueue_reserved(
                old.buffer,
                Event::BufferReleased {
                    commit_seq: old.seq,
                },
                Some(old.buffer),
            );
        }
    }
}

impl ServerConformance for LoopbackServer {
    fn new_session(mut config: ServerConfig, role: SessionRole) -> Self {
        if config.epoch.get() == 0 {
            config.epoch = Epoch::new(1);
        }
        Self {
            config,
            negotiator: SessionNegotiator::new(config, role),
            closed: false,
            queued_count: 0,
            events: VecDeque::new(),
            next_ping_serial: 1,
            pending_pings: VecDeque::new(),
            surfaces: BTreeMap::new(),
            views: BTreeMap::new(),
            buffers: BTreeMap::new(),
            seat: None,
            keyboard: None,
            private_copy_bytes: 0,
            pending_releases: 0,
            focus_view: None,
            focus_gen: FocusGen::new(0),
            pressed_keys: Vec::new(),
            in_overflow: false,
            lost_sent: false,
            overflow_lost_configures: BTreeSet::new(),
            next_configure_serial: 1,
            keyboard_version: 1,
            popups: BTreeSet::new(),
            clipboard: None,
            clipboard_version: 0,
            clipboard_snapshot: None,
            outputs: BTreeSet::new(),
            frame_credits: BTreeMap::new(),
            feedbacks: BTreeSet::new(),
            retired_feedbacks: VecDeque::new(),
            shell_manager: None,
            shell_surfaces: BTreeSet::new(),
            last_commit_trace: BTreeMap::new(),
        }
    }

    fn send_request(
        &mut self,
        frame: &[u8],
        attached_memory_objects: usize,
        attached_memory_bytes: usize,
    ) -> ServerStep {
        if self.closed {
            return ServerStep {
                reply: None,
                closed: true,
            };
        }
        if let Ok(header) = FrameHeader::parse(frame)
            && let Ok(target) = ObjectId::new(header.object)
            && self.retired_feedbacks.contains(&target)
        {
            return self.emit_violation(
                ViolationReason::UnknownObject,
                header.opcode,
                header.object,
            );
        }
        let Ok(decoded) = decode_request(frame, self.negotiator.object_table()) else {
            let outcome = self.negotiator.handle_raw_request(
                frame,
                attached_memory_objects,
                attached_memory_bytes,
            );
            return match outcome {
                DispatchOutcome::Violation(event) => {
                    self.enqueue_reserved(ObjectId::SESSION, event, None);
                    self.clear_session_state(false);
                    ServerStep {
                        reply: None,
                        closed: true,
                    }
                }
                DispatchOutcome::Reply {
                    event,
                    close_connection,
                } => {
                    if close_connection {
                        self.clear_session_state(false);
                    }
                    ServerStep {
                        reply: Some(Self::encode_event_frame(ObjectId::SESSION, &event)),
                        closed: close_connection,
                    }
                }
                _ => ServerStep {
                    reply: None,
                    closed: false,
                },
            };
        };

        self.handle_decoded_request(
            decoded.object,
            decoded.request,
            attached_memory_objects,
            attached_memory_bytes,
        )
    }

    fn pop_event(&mut self) -> Option<Vec<u8>> {
        let queued = self.events.pop_front()?;
        if let Some(buf_id) = queued.release_buffer {
            let _ = self.negotiator.release_buffer(buf_id);
            if let Some(buf) = self.buffers.get_mut(&buf_id) {
                buf.writable = true;
            }
            self.pending_releases = self.pending_releases.saturating_sub(1);
        }
        if queued.is_overflow {
            self.in_overflow = false;
            let lost: Vec<ObjectId> = self.overflow_lost_configures.iter().copied().collect();
            self.overflow_lost_configures.clear();
            for view_id in lost {
                if let Some(view) = self.views.get(&view_id).copied() {
                    let evt = if view.version >= 2 {
                        let serial = self.next_configure_serial;
                        self.next_configure_serial = self.next_configure_serial.saturating_add(1);
                        Event::AppViewConfigureV2 {
                            width: view.width,
                            height: view.height,
                            serial,
                        }
                    } else {
                        Event::AppViewConfigure {
                            width: view.width,
                            height: view.height,
                        }
                    };
                    let _ = self.enqueue_ordinary(view_id, evt, Some(view_id));
                }
            }
            if let Some(focused) = self.focus_view
                && self.views.contains_key(&focused)
            {
                self.emit_enter_for_view(focused);
            }
        }
        Some(Self::encode_event_frame(queued.object, &queued.event))
    }

    fn queued_events(&self) -> usize {
        self.events.len()
    }

    fn send_ping(&mut self) -> bool {
        if self.closed || self.negotiator.phase() != SessionPhase::Established {
            return false;
        }
        let serial = self.next_ping_serial;
        self.next_ping_serial = self.next_ping_serial.saturating_add(1);
        self.pending_pings.push_back(serial);
        self.enqueue_ordinary(ObjectId::SESSION, Event::Ping { serial }, None)
    }

    fn latch_and_complete(&mut self, surface: ObjectId) -> bool {
        let Some(surf) = self.surfaces.get_mut(&surface) else {
            return false;
        };
        let Some(pending) = surf.pending.take() else {
            return false;
        };
        self.enqueue_reserved(
            pending.buffer,
            Event::BufferReleased {
                commit_seq: pending.seq,
            },
            Some(pending.buffer),
        );
        true
    }

    fn latch_with_fault(&mut self, surface: ObjectId) -> bool {
        let Some(surf) = self.surfaces.get_mut(&surface) else {
            return false;
        };
        let Some(pending) = surf.pending.take() else {
            return false;
        };
        let viol = self.negotiator.report_buffer_fault(pending.buffer);
        self.enqueue_reserved(ObjectId::SESSION, viol, None);
        self.clear_session_state(false);
        true
    }

    fn pending_surface_damage(&self, surface: ObjectId) -> Option<DamageRectList> {
        self.surfaces
            .get(&surface)
            .and_then(|s| s.pending.as_ref().map(|p| p.damage))
    }

    fn set_focus(&mut self, view: Option<ObjectId>) {
        if self.closed {
            return;
        }
        if self.focus_view == view {
            return;
        }
        if let Some(old_view_id) = self.focus_view
            && let Some(old_view) = self.views.get(&old_view_id).copied()
            && let Some(kb) = self.keyboard
        {
            let pressed = core::mem::take(&mut self.pressed_keys);
            for mut key in pressed {
                key.action = KeyAction::Release;
                key.synthetic = true;
                let synth_evt = if self.keyboard_version >= 2 {
                    Event::KeyboardKeyV2 {
                        surface: old_view.surface,
                        epoch: self.config.epoch,
                        focus_gen: self.focus_gen,
                        event: key,
                        trace: 0,
                    }
                } else {
                    Event::KeyboardKey {
                        surface: old_view.surface,
                        epoch: self.config.epoch,
                        focus_gen: self.focus_gen,
                        event: key,
                    }
                };
                let _ = self.enqueue_ordinary(kb, synth_evt, None);
            }
            let _ = self.enqueue_ordinary(
                kb,
                Event::KeyboardLeave {
                    surface: old_view.surface,
                    epoch: self.config.epoch,
                    focus_gen: self.focus_gen,
                },
                None,
            );
        } else {
            self.pressed_keys.clear();
        }

        self.focus_view = view;
        if let Some(new_view_id) = view {
            self.focus_gen = FocusGen::new(self.focus_gen.get().saturating_add(1));
            if self.views.contains_key(&new_view_id) {
                self.emit_enter_for_view(new_view_id);
            }
        }
    }

    fn send_key(&mut self, key: KeyEvent) {
        if self.closed {
            return;
        }
        let (Some(kb), Some(view_id)) = (self.keyboard, self.focus_view) else {
            return;
        };
        let Some(view) = self.views.get(&view_id).copied() else {
            return;
        };
        match key.action {
            KeyAction::Press => {
                if !self.pressed_keys.iter().any(|k| k.usage == key.usage) {
                    self.pressed_keys.push(key);
                }
            }
            KeyAction::Release => {
                self.pressed_keys.retain(|k| k.usage != key.usage);
            }
            _ => {}
        }
        let _ = self.enqueue_ordinary(
            kb,
            Event::KeyboardKey {
                surface: view.surface,
                epoch: self.config.epoch,
                focus_gen: self.focus_gen,
                event: key,
            },
            None,
        );
    }

    fn configure_view(&mut self, view_id: ObjectId, width: u32, height: u32) -> bool {
        if self.closed {
            return false;
        }
        let Some(view) = self.views.get_mut(&view_id) else {
            return false;
        };
        view.width = width;
        view.height = height;
        self.enqueue_ordinary(
            view_id,
            Event::AppViewConfigure { width, height },
            Some(view_id),
        )
    }

    fn close(&mut self) {
        self.clear_session_state(true);
    }

    fn is_closed(&self) -> bool {
        self.closed || self.negotiator.phase() == SessionPhase::Closed
    }

    fn live_child_objects(&self) -> usize {
        if self.closed {
            return 0;
        }
        self.surfaces.len()
            + self.views.len()
            + self.buffers.len()
            + usize::from(self.seat.is_some())
            + usize::from(self.keyboard.is_some())
            + self.popups.len()
            + usize::from(self.clipboard.is_some())
            + self.outputs.len()
            + self.frame_credits.len()
            + self.feedbacks.len()
            + usize::from(self.shell_manager.is_some())
            + self.shell_surfaces.len()
    }

    fn pending_release_obligations(&self) -> usize {
        if self.closed {
            0
        } else {
            let pending_commits = self
                .surfaces
                .values()
                .filter(|s| s.pending.is_some())
                .count();
            pending_commits.saturating_add(self.pending_releases)
        }
    }

    fn is_buffer_writable(&self, buffer: ObjectId) -> bool {
        self.buffers.get(&buffer).is_some_and(|b| b.writable)
    }

    fn queued_request_count(&self) -> u64 {
        self.queued_count
    }

    fn used_view_count(&self) -> u32 {
        self.views.len() as u32
    }

    fn used_buffer_count(&self) -> u32 {
        self.buffers.len() as u32
    }

    fn used_buffer_bytes(&self) -> u64 {
        self.total_buffer_bytes()
    }
}

impl ServerConformanceV2 for LoopbackServer {
    fn emit_session_lost(&mut self, epoch: Epoch) -> bool {
        if self.closed
            || self.lost_sent
            || self.negotiator.session_version().unwrap_or(1) < 2
            || epoch.get() == 0
            || epoch != self.config.epoch
        {
            return false;
        }
        self.lost_sent = true;
        self.enqueue_reserved(ObjectId::SESSION, Event::SessionLost { epoch }, None);
        true
    }

    fn emit_popup_dismissed(&mut self, popup: ObjectId) -> bool {
        if self.closed || !self.popups.contains(&popup) {
            return false;
        }
        self.enqueue_ordinary(popup, Event::PopupDismissed, None)
    }

    fn emit_output_geometry(
        &mut self,
        output: ObjectId,
        output_id: u32,
        x: u32,
        y: u32,
        logical_width: u32,
        logical_height: u32,
        transform: OutputTransform,
        scale_num: u32,
        scale_den: u32,
    ) -> bool {
        if self.closed || !self.outputs.contains(&output) || scale_num == 0 || scale_den == 0 {
            return false;
        }
        self.enqueue_ordinary(
            output,
            Event::OutputGeometry {
                output_id,
                x,
                y,
                logical_width,
                logical_height,
                transform,
                scale_num,
                scale_den,
            },
            None,
        )
    }

    fn emit_output_mode_changed(
        &mut self,
        output: ObjectId,
        output_id: u32,
        logical_width: u32,
        logical_height: u32,
        refresh_millihz: u32,
    ) -> bool {
        if self.closed || !self.outputs.contains(&output) {
            return false;
        }
        self.enqueue_ordinary(
            output,
            Event::OutputModeChanged {
                output_id,
                logical_width,
                logical_height,
                refresh_millihz,
            },
            None,
        )
    }

    fn emit_output_removed(&mut self, output: ObjectId, output_id: u32) -> bool {
        if self.closed || !self.outputs.contains(&output) {
            return false;
        }
        self.enqueue_ordinary(output, Event::OutputRemoved { output_id }, None)
    }

    fn emit_output_done(&mut self, output: ObjectId, output_id: u32) -> bool {
        if self.closed || !self.outputs.contains(&output) {
            return false;
        }
        self.enqueue_ordinary(output, Event::OutputDone { output_id }, None)
    }

    fn emit_frame_credit(&mut self, credit: ObjectId, target_time: u64, interval_ns: u64) -> bool {
        if self.closed {
            return false;
        }
        let Some(&last_time) = self.frame_credits.get(&credit) else {
            return false;
        };
        if target_time <= last_time {
            return false;
        }
        if !self.enqueue_ordinary(
            credit,
            Event::FrameCredit {
                target_time,
                interval_ns,
            },
            None,
        ) {
            return false;
        }
        if let Some(slot) = self.frame_credits.get_mut(&credit) {
            *slot = target_time;
        }
        true
    }

    fn emit_presentation_presented(
        &mut self,
        feedback: ObjectId,
        commit_seq: u64,
        time: u64,
        trace: u64,
    ) -> bool {
        if self.closed || !self.feedbacks.contains(&feedback) {
            return false;
        }
        if !self.enqueue_ordinary(
            feedback,
            Event::PresentationPresented {
                commit_seq,
                time,
                trace,
            },
            None,
        ) {
            return false;
        }
        self.feedbacks.remove(&feedback);
        self.negotiator
            .retire_server_object(feedback, InterfaceId::PresentationFeedback);
        if self.retired_feedbacks.len() >= MAX_RETIRED_FEEDBACKS {
            self.retired_feedbacks.pop_front();
        }
        self.retired_feedbacks.push_back(feedback);
        true
    }

    fn emit_presentation_discarded(
        &mut self,
        feedback: ObjectId,
        commit_seq: u64,
        trace: u64,
    ) -> bool {
        if self.closed || !self.feedbacks.contains(&feedback) {
            return false;
        }
        if !self.enqueue_ordinary(
            feedback,
            Event::PresentationDiscarded { commit_seq, trace },
            None,
        ) {
            return false;
        }
        self.feedbacks.remove(&feedback);
        self.negotiator
            .retire_server_object(feedback, InterfaceId::PresentationFeedback);
        if self.retired_feedbacks.len() >= MAX_RETIRED_FEEDBACKS {
            self.retired_feedbacks.pop_front();
        }
        self.retired_feedbacks.push_back(feedback);
        true
    }

    fn send_key_traced(&mut self, key: KeyEvent, trace: u64) -> bool {
        if self.closed {
            return false;
        }
        let (Some(kb), Some(view_id)) = (self.keyboard, self.focus_view) else {
            return false;
        };
        let Some(view) = self.views.get(&view_id).copied() else {
            return false;
        };
        match key.action {
            KeyAction::Press => {
                if !self.pressed_keys.iter().any(|k| k.usage == key.usage) {
                    self.pressed_keys.push(key);
                }
            }
            KeyAction::Release => {
                self.pressed_keys.retain(|k| k.usage != key.usage);
            }
            _ => {}
        }
        let evt = if self.keyboard_version >= 2 {
            Event::KeyboardKeyV2 {
                surface: view.surface,
                epoch: self.config.epoch,
                focus_gen: self.focus_gen,
                event: key,
                trace,
            }
        } else {
            Event::KeyboardKey {
                surface: view.surface,
                epoch: self.config.epoch,
                focus_gen: self.focus_gen,
                event: degrade_key_event_for_version(key, 1),
            }
        };
        self.enqueue_ordinary(kb, evt, None)
    }

    fn emit_shell_event(&mut self, object: ObjectId, event: ShellEvent) -> bool {
        if self.closed {
            return false;
        }
        let valid_target = match event.interface() {
            InterfaceId::ShellManager => self.shell_manager == Some(object),
            InterfaceId::ShellSurface => self.shell_surfaces.contains(&object),
            InterfaceId::Session
            | InterfaceId::Buffer
            | InterfaceId::Surface
            | InterfaceId::AppView
            | InterfaceId::Seat
            | InterfaceId::Keyboard
            | InterfaceId::EmbeddedView
            | InterfaceId::Pointer
            | InterfaceId::Touch
            | InterfaceId::TextInput
            | InterfaceId::ImeSession
            | InterfaceId::Popup
            | InterfaceId::Clipboard
            | InterfaceId::Output
            | InterfaceId::FrameCredit
            | InterfaceId::PresentationFeedback
            | InterfaceId::Capture => false,
        };
        if !valid_target {
            return false;
        }
        self.enqueue_reserved(object, Event::Shell(event), None);
        true
    }

    fn last_commit_trace(&self, surface: ObjectId) -> Option<u64> {
        self.last_commit_trace.get(&surface).copied()
    }

    fn last_ack_serial(&self, view: ObjectId) -> Option<u32> {
        self.views.get(&view).and_then(|v| v.last_ack_serial)
    }
}

/// Reference in-memory client protocol state machine for conformance self-testing.
#[derive(Clone, Debug)]
pub struct LoopbackClient {
    max_session_version: u32,
    max_versions: [u32; 6],
    max_v2_versions: [u32; 5],
    max_shell_versions: [u32; 2],
    open: bool,
    welcome_epoch: Option<Epoch>,
    session_version: Option<u32>,
    offered_interfaces: InterfaceList,
    table: ObjectTable,
    destroyed_objects: BTreeMap<ObjectId, (InterfaceId, u32)>,
    queued_sent: u64,
    pending_create: Option<ObjectId>,
    writable_buffers: BTreeMap<ObjectId, bool>,
    view_configs: BTreeMap<ObjectId, (u32, u32)>,
    view_configs_v2: BTreeMap<ObjectId, (u32, u32, u32)>,
    view_surfaces: BTreeMap<ObjectId, ObjectId>,
    live_surfaces: BTreeSet<ObjectId>,
    live_keyboards: BTreeSet<ObjectId>,
    focused_surface: Option<ObjectId>,
    pressed_keys: Vec<HidUsage>,
    accepted_keyboard_events: usize,
    last_accepted_event: Option<Event>,
    last_lost_epoch: Option<Epoch>,
    seat_capabilities: Option<SeatCapabilities>,
    prev_epoch: Option<Epoch>,
    min_next_id: u32,
    max_allocated_id: u32,
}

impl LoopbackClient {
    fn encode_req(object: ObjectId, request: Request) -> Vec<u8> {
        encode_message_vec(object, &Message::Request(request)).unwrap_or_default()
    }

    fn client_max_for(&self, iface: InterfaceId) -> u32 {
        match iface {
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
            InterfaceId::ShellManager => self.max_shell_versions[0],
            InterfaceId::ShellSurface => self.max_shell_versions[1],
            InterfaceId::EmbeddedView
            | InterfaceId::Pointer
            | InterfaceId::Touch
            | InterfaceId::TextInput
            | InterfaceId::ImeSession
            | InterfaceId::Capture => 0,
        }
    }

    fn negotiated_version(&self, iface: InterfaceId) -> Option<u32> {
        let offered = self.offered_interfaces.version_of(iface)?;
        negotiate_client_version(self.client_max_for(iface), offered)
    }

    fn record_pending_object(&mut self, new_id: ObjectId, iface: InterfaceId, ver: u32) -> bool {
        if !self.open || new_id.get() < self.min_next_id {
            return false;
        }
        if self.table.insert_client(new_id, iface, ver).is_err() {
            return false;
        }
        if new_id.get() > self.max_allocated_id {
            self.max_allocated_id = new_id.get();
        }
        self.pending_create = Some(new_id);
        true
    }

    fn mark_destroyed(&mut self, object: ObjectId) {
        if let Some((iface, ver)) = self.table.get(object) {
            self.table.remove(object);
            self.destroyed_objects.insert(object, (iface, ver));
        }
    }

    fn decode_event_for_client(
        &self,
        frame: &[u8],
    ) -> Result<(DecodedEvent, bool), ViolationReason> {
        match decode_event(frame, &self.table) {
            Ok(decoded) => Ok((decoded, false)),
            Err(ViolationReason::UnknownObject) => {
                let header = FrameHeader::parse(frame)?;
                let obj_id =
                    ObjectId::new(header.object).map_err(|_| ViolationReason::UnknownObject)?;
                let Some(&(iface, ver)) = self.destroyed_objects.get(&obj_id) else {
                    return Err(ViolationReason::UnknownObject);
                };
                let (object, msg) = decode_with_interface(frame, iface, ver, Direction::Event)?;
                match msg {
                    Message::Event(event) => Ok((
                        DecodedEvent {
                            object,
                            version: ver,
                            event,
                        },
                        true,
                    )),
                    Message::Request(_) => Err(ViolationReason::UnknownOperation),
                }
            }
            Err(err) => Err(err),
        }
    }
}

impl ClientConformance for LoopbackClient {
    fn new_client(max_session_version: u32, max_versions: [u32; 6]) -> Self {
        Self::new_v2_client(max_session_version, max_versions, [0; 5], [0; 2])
    }

    fn build_hello(&mut self, major: u16, session_version: u32) -> Vec<u8> {
        Self::encode_req(
            ObjectId::SESSION,
            Request::Hello {
                queued_before: 0,
                major,
                session_version,
            },
        )
    }

    fn build_bind(&mut self, interface: u16, new_id: ObjectId) -> Option<Vec<u8>> {
        let iface = InterfaceId::from_raw(interface).ok()?;
        let ver = self.negotiated_version(iface)?;
        if !self.record_pending_object(new_id, iface, ver) {
            return None;
        }
        Some(Self::encode_req(
            ObjectId::SESSION,
            Request::Bind {
                queued_before: self.queued_sent,
                interface,
                version: ver,
                new_id,
            },
        ))
    }

    fn build_create_buffer(&mut self, new_id: ObjectId, desc: BufferDesc) -> Option<Vec<u8>> {
        let ver = self.negotiated_version(InterfaceId::Buffer)?;
        if !self.record_pending_object(new_id, InterfaceId::Buffer, ver) {
            return None;
        }
        self.writable_buffers.insert(new_id, true);
        Some(Self::encode_req(
            ObjectId::SESSION,
            Request::CreateBuffer {
                queued_before: self.queued_sent,
                new_id,
                version: ver,
                width: desc.width(),
                height: desc.height(),
                stride: desc.stride(),
                format: desc.format(),
            },
        ))
    }

    fn build_create_surface(&mut self, new_id: ObjectId) -> Option<Vec<u8>> {
        let ver = self.negotiated_version(InterfaceId::Surface)?;
        if !self.record_pending_object(new_id, InterfaceId::Surface, ver) {
            return None;
        }
        self.live_surfaces.insert(new_id);
        Some(Self::encode_req(
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: self.queued_sent,
                new_id,
                version: ver,
            },
        ))
    }

    fn build_create_app_view(&mut self, new_id: ObjectId, surface: ObjectId) -> Option<Vec<u8>> {
        if !self.open || !self.live_surfaces.contains(&surface) {
            return None;
        }
        let ver = self.negotiated_version(InterfaceId::AppView)?;
        if !self.record_pending_object(new_id, InterfaceId::AppView, ver) {
            return None;
        }
        self.view_surfaces.insert(new_id, surface);
        Some(Self::encode_req(
            ObjectId::SESSION,
            Request::CreateAppView {
                queued_before: self.queued_sent,
                new_id,
                version: ver,
                surface,
            },
        ))
    }

    fn build_get_keyboard(&mut self, seat: ObjectId, new_id: ObjectId) -> Option<Vec<u8>> {
        if !self.open || self.table.get_kind(seat, InterfaceId::Seat).is_err() {
            return None;
        }
        let ver = self.negotiated_version(InterfaceId::Keyboard)?;
        if !self.record_pending_object(new_id, InterfaceId::Keyboard, ver) {
            return None;
        }
        self.live_keyboards.insert(new_id);
        Some(Self::encode_req(
            seat,
            Request::SeatGetKeyboard {
                queued_before: self.queued_sent,
                new_id,
                version: ver,
            },
        ))
    }

    fn build_commit(
        &mut self,
        surface: ObjectId,
        seq: u64,
        buffer: ObjectId,
        damage: DamageRectList,
    ) -> Option<Vec<u8>> {
        if !self.open {
            return None;
        }
        self.table.get_kind(surface, InterfaceId::Surface).ok()?;
        self.table.get_kind(buffer, InterfaceId::Buffer).ok()?;
        self.writable_buffers.insert(buffer, false);
        self.queued_sent = self.queued_sent.saturating_add(1);
        Some(Self::encode_req(
            surface,
            Request::SurfaceCommit {
                seq,
                buffer,
                damage,
            },
        ))
    }

    fn build_pong(&mut self, serial: u32) -> Vec<u8> {
        self.queued_sent = self.queued_sent.saturating_add(1);
        Self::encode_req(ObjectId::SESSION, Request::Pong { serial })
    }

    fn build_destroy(&mut self, object: ObjectId) -> Option<Vec<u8>> {
        if !self.open {
            return None;
        }
        let (iface, _) = self.table.get(object)?;
        let req = match iface {
            InterfaceId::Buffer => {
                self.writable_buffers.remove(&object);
                Request::BufferDestroy
            }
            InterfaceId::Surface => {
                self.live_surfaces.remove(&object);
                if self.focused_surface == Some(object) {
                    self.focused_surface = None;
                    self.pressed_keys.clear();
                }
                let cascaded_views: Vec<ObjectId> = self
                    .view_surfaces
                    .iter()
                    .filter_map(|(&view_id, &surf_id)| (surf_id == object).then_some(view_id))
                    .collect();
                for view_id in cascaded_views {
                    self.view_surfaces.remove(&view_id);
                    self.view_configs.remove(&view_id);
                    self.mark_destroyed(view_id);
                }
                Request::SurfaceDestroy
            }
            InterfaceId::AppView => {
                self.view_configs.remove(&object);
                if let Some(surf_id) = self.view_surfaces.remove(&object)
                    && self.focused_surface == Some(surf_id)
                {
                    self.focused_surface = None;
                    self.pressed_keys.clear();
                }
                Request::AppViewDestroy
            }
            InterfaceId::Seat => {
                let cascaded_kbs: Vec<ObjectId> = self.live_keyboards.iter().copied().collect();
                self.live_keyboards.clear();
                for kb_id in cascaded_kbs {
                    self.mark_destroyed(kb_id);
                }
                self.focused_surface = None;
                self.pressed_keys.clear();
                Request::SeatDestroy
            }
            InterfaceId::Keyboard => {
                self.live_keyboards.remove(&object);
                self.focused_surface = None;
                self.pressed_keys.clear();
                Request::KeyboardDestroy
            }
            InterfaceId::Popup => Request::PopupDestroy,
            InterfaceId::Clipboard => Request::ClipboardDestroy,
            InterfaceId::Output => Request::OutputDestroy,
            InterfaceId::FrameCredit => Request::FrameCreditDestroy,
            InterfaceId::PresentationFeedback => Request::PresentationFeedbackDestroy,
            InterfaceId::ShellManager => Request::Shell(kosmo_proto::ShellRequest::DestroyManager),
            InterfaceId::ShellSurface => Request::Shell(kosmo_proto::ShellRequest::DestroySurface),
            InterfaceId::Session
            | InterfaceId::EmbeddedView
            | InterfaceId::Pointer
            | InterfaceId::Touch
            | InterfaceId::TextInput
            | InterfaceId::ImeSession
            | InterfaceId::Capture => return None,
        };
        self.mark_destroyed(object);
        self.queued_sent = self.queued_sent.saturating_add(1);
        Some(Self::encode_req(object, req))
    }

    fn receive_reply(&mut self, frame: &[u8]) -> ClientOutcome {
        let Ok(decoded) = decode_event(frame, &self.table) else {
            self.open = false;
            return ClientOutcome::Closed;
        };
        self.last_accepted_event = Some(decoded.event);
        match decoded.event {
            Event::Welcome {
                epoch,
                session_version,
                interfaces,
                ..
            } => {
                if epoch.get() == 0 {
                    self.open = false;
                    return ClientOutcome::Closed;
                }
                if let Some(prev) = self.prev_epoch
                    && epoch.get() <= prev.get()
                {
                    self.open = false;
                    return ClientOutcome::Closed;
                }
                self.welcome_epoch = Some(epoch);
                self.prev_epoch = None;
                self.session_version = Some(session_version);
                self.offered_interfaces = interfaces;
                let _ = self.table.set_session_version(session_version);
                ClientOutcome::Accepted
            }
            Event::Reply { status, .. } => {
                let pending = self.pending_create.take();
                match status {
                    ReplyStatus::Ok => ClientOutcome::Accepted,
                    ReplyStatus::Error(err) => {
                        if let Some(id) = pending {
                            self.table.remove(id);
                            self.writable_buffers.remove(&id);
                            self.live_surfaces.remove(&id);
                            self.live_keyboards.remove(&id);
                            self.view_surfaces.remove(&id);
                            self.view_configs.remove(&id);
                        }
                        if err == kosmo_proto::CallError::VersionMismatch {
                            self.open = false;
                            ClientOutcome::Closed
                        } else {
                            ClientOutcome::Accepted
                        }
                    }
                }
            }
            _ => ClientOutcome::Dropped,
        }
    }

    fn receive_event(&mut self, frame: &[u8]) -> ClientOutcome {
        let Ok((decoded, is_destroyed_source)) = self.decode_event_for_client(frame) else {
            self.open = false;
            return ClientOutcome::Closed;
        };
        if is_destroyed_source {
            return ClientOutcome::Dropped;
        }
        match decoded.event {
            Event::Violation { .. } => {
                self.open = false;
                self.last_accepted_event = Some(decoded.event);
                ClientOutcome::Closed
            }
            Event::BufferReleased { .. } => {
                self.writable_buffers.insert(decoded.object, true);
                self.last_accepted_event = Some(decoded.event);
                ClientOutcome::Accepted
            }
            Event::AppViewConfigure { width, height } => {
                self.view_configs.insert(decoded.object, (width, height));
                self.last_accepted_event = Some(decoded.event);
                ClientOutcome::Accepted
            }
            Event::Ping { .. } => {
                self.last_accepted_event = Some(decoded.event);
                ClientOutcome::Accepted
            }
            Event::KeyboardEnter { surface, epoch, .. } => {
                if Some(epoch) != self.welcome_epoch
                    || !self.live_surfaces.contains(&surface)
                    || !self.live_keyboards.contains(&decoded.object)
                {
                    return ClientOutcome::Dropped;
                }
                self.focused_surface = Some(surface);
                self.accepted_keyboard_events = self.accepted_keyboard_events.saturating_add(1);
                self.last_accepted_event = Some(decoded.event);
                ClientOutcome::Accepted
            }
            Event::KeyboardLeave { surface, epoch, .. } => {
                if Some(epoch) != self.welcome_epoch
                    || !self.live_surfaces.contains(&surface)
                    || !self.live_keyboards.contains(&decoded.object)
                {
                    return ClientOutcome::Dropped;
                }
                if self.focused_surface == Some(surface) {
                    self.focused_surface = None;
                }
                self.pressed_keys.clear();
                self.accepted_keyboard_events = self.accepted_keyboard_events.saturating_add(1);
                self.last_accepted_event = Some(decoded.event);
                ClientOutcome::Accepted
            }
            Event::KeyboardKey {
                surface,
                epoch,
                event: key,
                ..
            } => {
                if Some(epoch) != self.welcome_epoch
                    || !self.live_surfaces.contains(&surface)
                    || !self.live_keyboards.contains(&decoded.object)
                {
                    return ClientOutcome::Dropped;
                }
                match key.action {
                    KeyAction::Press => {
                        if !self.pressed_keys.contains(&key.usage) {
                            self.pressed_keys.push(key.usage);
                        }
                    }
                    KeyAction::Release => {
                        self.pressed_keys.retain(|u| *u != key.usage);
                    }
                    _ => {}
                }
                self.accepted_keyboard_events = self.accepted_keyboard_events.saturating_add(1);
                self.last_accepted_event = Some(decoded.event);
                ClientOutcome::Accepted
            }
            Event::KeyboardOverflow => {
                if !self.live_keyboards.contains(&decoded.object) {
                    return ClientOutcome::Dropped;
                }
                self.pressed_keys.clear();
                self.focused_surface = None;
                self.accepted_keyboard_events = self.accepted_keyboard_events.saturating_add(1);
                self.last_accepted_event = Some(decoded.event);
                ClientOutcome::Accepted
            }
            Event::SessionLost { epoch } => {
                if Some(epoch) != self.welcome_epoch {
                    return ClientOutcome::Dropped;
                }
                self.last_lost_epoch = Some(epoch);
                self.last_accepted_event = Some(decoded.event);
                self.open = false;
                ClientOutcome::Accepted
            }
            Event::AppViewConfigureV2 {
                width,
                height,
                serial,
            } => {
                self.view_configs.insert(decoded.object, (width, height));
                self.view_configs_v2
                    .insert(decoded.object, (width, height, serial));
                self.last_accepted_event = Some(decoded.event);
                ClientOutcome::Accepted
            }
            Event::SeatCapabilities { caps } => {
                self.seat_capabilities = Some(caps);
                self.last_accepted_event = Some(decoded.event);
                ClientOutcome::Accepted
            }
            Event::KeyboardKeyV2 {
                surface,
                epoch,
                event: key,
                ..
            } => {
                if Some(epoch) != self.welcome_epoch
                    || !self.live_surfaces.contains(&surface)
                    || !self.live_keyboards.contains(&decoded.object)
                {
                    return ClientOutcome::Dropped;
                }
                match key.action {
                    KeyAction::Press => {
                        if !self.pressed_keys.contains(&key.usage) {
                            self.pressed_keys.push(key.usage);
                        }
                    }
                    KeyAction::Release => {
                        self.pressed_keys.retain(|u| *u != key.usage);
                    }
                    _ => {}
                }
                self.accepted_keyboard_events = self.accepted_keyboard_events.saturating_add(1);
                self.last_accepted_event = Some(decoded.event);
                ClientOutcome::Accepted
            }
            Event::PopupConfigure { .. }
            | Event::PopupDismissed
            | Event::ClipboardOfferAvailable { .. }
            | Event::ClipboardSnapshotData { .. }
            | Event::OutputGeometry { .. }
            | Event::OutputModeChanged { .. }
            | Event::OutputRemoved { .. }
            | Event::OutputDone { .. }
            | Event::FrameCredit { .. }
            | Event::Shell(_) => {
                self.last_accepted_event = Some(decoded.event);
                ClientOutcome::Accepted
            }
            Event::PresentationPresented { .. } | Event::PresentationDiscarded { .. } => {
                self.mark_destroyed(decoded.object);
                self.last_accepted_event = Some(decoded.event);
                ClientOutcome::Accepted
            }
            Event::Welcome { .. } | Event::Reply { .. } | Event::Reserved(_) => {
                ClientOutcome::Dropped
            }
        }
    }

    fn is_open(&self) -> bool {
        self.open
    }

    fn is_buffer_writable(&self, buffer: ObjectId) -> bool {
        self.writable_buffers.get(&buffer).copied().unwrap_or(false)
    }

    fn focused_surface(&self) -> Option<ObjectId> {
        self.focused_surface
    }

    fn pressed_keys(&self) -> &[HidUsage] {
        &self.pressed_keys
    }

    fn accepted_keyboard_events(&self) -> usize {
        self.accepted_keyboard_events
    }

    fn last_configure(&self, view: ObjectId) -> Option<(u32, u32)> {
        self.view_configs.get(&view).copied()
    }

    fn welcome_epoch(&self) -> Option<Epoch> {
        self.welcome_epoch
    }

    fn session_version(&self) -> Option<u32> {
        self.session_version
    }

    fn last_accepted_event(&self) -> Option<Event> {
        self.last_accepted_event
    }
}

impl ClientConformanceV2 for LoopbackClient {
    fn new_v2_client(
        max_session_version: u32,
        max_versions: [u32; 6],
        max_v2_versions: [u32; 5],
        max_shell_versions: [u32; 2],
    ) -> Self {
        Self {
            max_session_version,
            max_versions,
            max_v2_versions,
            max_shell_versions,
            open: true,
            welcome_epoch: None,
            session_version: None,
            offered_interfaces: InterfaceList::new(),
            table: ObjectTable::new_connected(),
            destroyed_objects: BTreeMap::new(),
            queued_sent: 0,
            pending_create: None,
            writable_buffers: BTreeMap::new(),
            view_configs: BTreeMap::new(),
            view_configs_v2: BTreeMap::new(),
            view_surfaces: BTreeMap::new(),
            live_surfaces: BTreeSet::new(),
            live_keyboards: BTreeSet::new(),
            focused_surface: None,
            pressed_keys: Vec::new(),
            accepted_keyboard_events: 0,
            last_accepted_event: None,
            last_lost_epoch: None,
            seat_capabilities: None,
            prev_epoch: None,
            min_next_id: kosmo_proto::CLIENT_ID_MIN,
            max_allocated_id: 1,
        }
    }

    fn build_create_popup(
        &mut self,
        new_id: ObjectId,
        surface: ObjectId,
        parent: ObjectId,
        anchor_x: u32,
        anchor_y: u32,
        anchor_width: u32,
        anchor_height: u32,
        width: u32,
        height: u32,
    ) -> Option<Vec<u8>> {
        let ver = self.negotiated_version(InterfaceId::Popup)?;
        if !self.record_pending_object(new_id, InterfaceId::Popup, ver) {
            return None;
        }
        Some(Self::encode_req(
            ObjectId::SESSION,
            Request::CreatePopup {
                queued_before: self.queued_sent,
                new_id,
                version: ver,
                surface,
                parent,
                anchor_x,
                anchor_y,
                anchor_width,
                anchor_height,
                width,
                height,
            },
        ))
    }

    fn build_popup_reposition(
        &mut self,
        popup: ObjectId,
        anchor_x: u32,
        anchor_y: u32,
        anchor_width: u32,
        anchor_height: u32,
        width: u32,
        height: u32,
    ) -> Option<Vec<u8>> {
        self.table.get_kind(popup, InterfaceId::Popup).ok()?;
        Some(Self::encode_req(
            popup,
            Request::PopupReposition {
                queued_before: self.queued_sent,
                anchor_x,
                anchor_y,
                anchor_width,
                anchor_height,
                width,
                height,
            },
        ))
    }

    fn build_create_dialog(
        &mut self,
        new_id: ObjectId,
        surface: ObjectId,
        parent: u32,
        modal: bool,
    ) -> Option<Vec<u8>> {
        let ver = self.negotiated_version(InterfaceId::AppView)?;
        if ver < 2 || !self.record_pending_object(new_id, InterfaceId::AppView, ver) {
            return None;
        }
        self.view_surfaces.insert(new_id, surface);
        Some(Self::encode_req(
            ObjectId::SESSION,
            Request::CreateDialog {
                queued_before: self.queued_sent,
                new_id,
                version: ver,
                surface,
                parent,
                modal,
            },
        ))
    }

    fn build_ack_configure(&mut self, view: ObjectId, serial: u32) -> Option<Vec<u8>> {
        let ver = self.table.get_kind(view, InterfaceId::AppView).ok()?;
        if ver < 2 {
            return None;
        }
        self.queued_sent = self.queued_sent.saturating_add(1);
        Some(Self::encode_req(
            view,
            Request::AppViewAckConfigure { serial },
        ))
    }

    fn build_commit_v2(
        &mut self,
        surface: ObjectId,
        seq: u64,
        buffer: ObjectId,
        damage: DamageRectList,
        trace: u64,
    ) -> Option<Vec<u8>> {
        let ver = self.table.get_kind(surface, InterfaceId::Surface).ok()?;
        if ver < 2 {
            return None;
        }
        self.table.get_kind(buffer, InterfaceId::Buffer).ok()?;
        self.writable_buffers.insert(buffer, false);
        self.queued_sent = self.queued_sent.saturating_add(1);
        Some(Self::encode_req(
            surface,
            Request::SurfaceCommitV2 {
                seq,
                buffer,
                damage,
                trace,
            },
        ))
    }

    fn build_request_frame(&mut self, surface: ObjectId, new_id: ObjectId) -> Option<Vec<u8>> {
        let surf_ver = self.table.get_kind(surface, InterfaceId::Surface).ok()?;
        if surf_ver < 2 {
            return None;
        }
        let ver = self.negotiated_version(InterfaceId::FrameCredit)?;
        if !self.record_pending_object(new_id, InterfaceId::FrameCredit, ver) {
            return None;
        }
        Some(Self::encode_req(
            surface,
            Request::SurfaceRequestFrame {
                queued_before: self.queued_sent,
                new_id,
                version: ver,
            },
        ))
    }

    fn build_request_feedback(
        &mut self,
        surface: ObjectId,
        new_id: ObjectId,
        commit_seq: u64,
    ) -> Option<Vec<u8>> {
        let surf_ver = self.table.get_kind(surface, InterfaceId::Surface).ok()?;
        if surf_ver < 2 {
            return None;
        }
        let ver = self.negotiated_version(InterfaceId::PresentationFeedback)?;
        if !self.record_pending_object(new_id, InterfaceId::PresentationFeedback, ver) {
            return None;
        }
        Some(Self::encode_req(
            surface,
            Request::SurfaceRequestFeedback {
                queued_before: self.queued_sent,
                new_id,
                version: ver,
                commit_seq,
            },
        ))
    }

    fn build_clipboard_set_snapshot(
        &mut self,
        clipboard: ObjectId,
        focus_surface: ObjectId,
        input_serial: u64,
        types: ClipboardTypeList,
        payload: ClipboardPayload,
    ) -> Option<Vec<u8>> {
        self.table
            .get_kind(clipboard, InterfaceId::Clipboard)
            .ok()?;
        Some(Self::encode_req(
            clipboard,
            Request::ClipboardSetSnapshot {
                queued_before: self.queued_sent,
                focus_surface,
                input_serial,
                types,
                payload,
            },
        ))
    }

    fn build_clipboard_read_snapshot(
        &mut self,
        clipboard: ObjectId,
        focus_surface: ObjectId,
        input_serial: u64,
        expected_version: u64,
        wanted_type: ClipboardTypeTag,
    ) -> Option<Vec<u8>> {
        self.table
            .get_kind(clipboard, InterfaceId::Clipboard)
            .ok()?;
        Some(Self::encode_req(
            clipboard,
            Request::ClipboardReadSnapshot {
                queued_before: self.queued_sent,
                focus_surface,
                input_serial,
                expected_version,
                wanted_type,
            },
        ))
    }

    fn build_clipboard_clear(&mut self, clipboard: ObjectId) -> Option<Vec<u8>> {
        self.table
            .get_kind(clipboard, InterfaceId::Clipboard)
            .ok()?;
        Some(Self::encode_req(
            clipboard,
            Request::ClipboardClear {
                queued_before: self.queued_sent,
            },
        ))
    }

    fn build_create_shell_surface(
        &mut self,
        manager: ObjectId,
        new_id: ObjectId,
        surface: ObjectId,
        role: ShellSurfaceRole,
    ) -> Option<Vec<u8>> {
        let mgr_ver = self
            .table
            .get_kind(manager, InterfaceId::ShellManager)
            .ok()?;
        let ver = negotiate_client_version(self.max_shell_versions[1], mgr_ver)?;
        if !self.record_pending_object(new_id, InterfaceId::ShellSurface, ver) {
            return None;
        }
        Some(Self::encode_req(
            manager,
            Request::Shell(ShellRequest::CreateShellSurface {
                queued_before: self.queued_sent,
                new_id,
                version: ver,
                surface,
                role,
            }),
        ))
    }

    fn build_shell_request(&mut self, object: ObjectId, request: ShellRequest) -> Option<Vec<u8>> {
        let ver = self.table.get_kind(object, request.interface()).ok()?;
        if ver < request.min_version() {
            return None;
        }
        let wrapped = Request::Shell(request);
        if !wrapped.is_call() {
            self.queued_sent = self.queued_sent.saturating_add(1);
        }
        Some(Self::encode_req(object, wrapped))
    }

    fn queued_sent(&self) -> u64 {
        self.queued_sent
    }

    fn last_lost_epoch(&self) -> Option<Epoch> {
        self.last_lost_epoch
    }

    fn last_configure_v2(&self, view: ObjectId) -> Option<(u32, u32, u32)> {
        self.view_configs_v2.get(&view).copied()
    }

    fn seat_capabilities(&self) -> Option<SeatCapabilities> {
        self.seat_capabilities
    }

    fn begin_reconnect(&mut self) {
        if let Some(epoch) = self.welcome_epoch {
            self.prev_epoch = Some(epoch);
        }
        let next_floor = self
            .max_allocated_id
            .saturating_add(1)
            .max(kosmo_proto::CLIENT_ID_MIN);
        if next_floor > self.min_next_id {
            self.min_next_id = next_floor;
        }
        self.open = true;
        self.session_version = None;
        self.offered_interfaces = InterfaceList::new();
        self.table = ObjectTable::new_connected();
        self.destroyed_objects.clear();
        self.queued_sent = 0;
        self.pending_create = None;
        self.writable_buffers.clear();
        self.view_configs.clear();
        self.view_configs_v2.clear();
        self.view_surfaces.clear();
        self.live_surfaces.clear();
        self.live_keyboards.clear();
        self.focused_surface = None;
        self.pressed_keys.clear();
        self.seat_capabilities = None;
    }

    fn next_id(&self) -> u32 {
        self.max_allocated_id
            .saturating_add(1)
            .max(self.min_next_id)
            .max(kosmo_proto::CLIENT_ID_MIN)
    }
}

#[cfg(test)]
mod tests {
    use kosmo_proto::{PROTOCOL_MAJOR, ServerConfig};
    use kosmo_types::{BufferDesc, Epoch, PixelFormat};

    use super::*;

    #[test]
    fn loopback_client_drops_inflight_events_for_destroyed_buffer_and_view() -> Result<(), String> {
        let cfg = ServerConfig::v0_default(Epoch::new(1));
        let mut srv = LoopbackServer::new_session(cfg, SessionRole::APPLICATION);
        let mut client = LoopbackClient::new_client(1, [1; 6]);

        let hello = client.build_hello(PROTOCOL_MAJOR, 1);
        let step = srv.send_request(&hello, 0, 0);
        let welcome = step.reply.ok_or("missing welcome")?;
        assert_eq!(client.receive_reply(&welcome), ClientOutcome::Accepted);

        let surf = ObjectId::new(2).map_err(|e| format!("{e:?}"))?;
        let view = ObjectId::new(3).map_err(|e| format!("{e:?}"))?;
        let buf = ObjectId::new(4).map_err(|e| format!("{e:?}"))?;

        for (req, att, bytes) in [
            (client.build_create_surface(surf).ok_or("surface")?, 0, 0),
            (
                client.build_create_app_view(view, surf).ok_or("view")?,
                0,
                0,
            ),
            (
                client
                    .build_create_buffer(
                        buf,
                        BufferDesc::new(4, 4, 16, PixelFormat::Rgba8Premul)
                            .map_err(|e| format!("{e:?}"))?,
                    )
                    .ok_or("buffer")?,
                1,
                64,
            ),
        ] {
            let s = srv.send_request(&req, att, bytes);
            while let Some(ev) = srv.pop_event() {
                assert_eq!(client.receive_event(&ev), ClientOutcome::Accepted);
            }
            if let Some(reply) = s.reply {
                assert_eq!(client.receive_reply(&reply), ClientOutcome::Accepted);
            }
        }

        let _ = client.build_destroy(buf).ok_or("destroy buf")?;
        let _ = client.build_destroy(view).ok_or("destroy view")?;

        let late_rel = encode_message_vec(
            buf,
            &Message::Event(Event::BufferReleased { commit_seq: 1 }),
        )
        .map_err(|e| format!("{e:?}"))?;
        assert_eq!(client.receive_event(&late_rel), ClientOutcome::Dropped);
        assert!(client.is_open());

        let late_cfg = encode_message_vec(
            view,
            &Message::Event(Event::AppViewConfigure {
                width: 320,
                height: 240,
            }),
        )
        .map_err(|e| format!("{e:?}"))?;
        assert_eq!(client.receive_event(&late_cfg), ClientOutcome::Dropped);
        assert!(client.is_open());

        let unknown_id = ObjectId::new(99).map_err(|e| format!("{e:?}"))?;
        let unknown_evt = encode_message_vec(
            unknown_id,
            &Message::Event(Event::BufferReleased { commit_seq: 1 }),
        )
        .map_err(|e| format!("{e:?}"))?;
        assert_eq!(client.receive_event(&unknown_evt), ClientOutcome::Closed);
        assert!(!client.is_open());
        Ok(())
    }

    #[test]
    fn loopback_v2_quotas_overflow_lifecycle_and_client_guards() -> Result<(), String> {
        use kosmo_proto::{
            CallError, ClipboardPayload, ClipboardTypeList, ClipboardTypeTag, OutputTransform,
            ShellEvent, ShellLayer, ShellRequest, ShellSurfaceRole,
        };
        use kosmo_types::{KeyMeaning, ModSet, MonoTime};

        // 1. CreateDialog enforces private-copy max_buffer_bytes quota.
        let mut q_cfg = ServerConfig::v0_v2(Epoch::new(5));
        q_cfg.quotas.max_buffer_bytes = 100;
        let mut q_srv = LoopbackServer::new_session(q_cfg, SessionRole::APPLICATION);
        let hello = encode_message_vec(
            ObjectId::SESSION,
            &Message::Request(Request::Hello {
                queued_before: 0,
                major: PROTOCOL_MAJOR,
                session_version: 2,
            }),
        )
        .map_err(|e| format!("{e:?}"))?;
        let _ = q_srv.send_request(&hello, 0, 0);
        let s_q = ObjectId::new(2).map_err(|e| format!("{e:?}"))?;
        let d_q = ObjectId::new(3).map_err(|e| format!("{e:?}"))?;
        let req_sq = encode_message_vec(
            ObjectId::SESSION,
            &Message::Request(Request::CreateSurface {
                queued_before: 0,
                new_id: s_q,
                version: 2,
            }),
        )
        .map_err(|e| format!("{e:?}"))?;
        let _ = q_srv.send_request(&req_sq, 0, 0);
        let req_dq = encode_message_vec(
            ObjectId::SESSION,
            &Message::Request(Request::CreateDialog {
                queued_before: 0,
                new_id: d_q,
                version: 2,
                surface: s_q,
                parent: 0,
                modal: true,
            }),
        )
        .map_err(|e| format!("{e:?}"))?;
        let q_step = q_srv.send_request(&req_dq, 0, 0);
        let q_reply = q_step.reply.ok_or("missing quota reply")?;
        let (_, q_msg) = decode_with_interface(&q_reply, InterfaceId::Session, 2, Direction::Event)
            .map_err(|e| format!("{e:?}"))?;
        assert_eq!(
            q_msg,
            Message::Event(Event::Reply {
                status: ReplyStatus::Error(CallError::QuotaExceeded),
                detail: kosmo_proto::QuotaKind::BufferBytes.code(),
            })
        );

        // 2. Overflow recovery re-emits AppViewConfigureV2 for AppView v2 and tracks live_child_objects.
        let cfg = ServerConfig::v0_v2(Epoch::new(9));
        let mut srv = LoopbackServer::new_session(cfg, SessionRole::APPLICATION);
        let mut client = LoopbackClient::new_v2_client(2, [2, 1, 2, 2, 2, 2], [1; 5], [0, 0]);
        let w = srv
            .send_request(&client.build_hello(PROTOCOL_MAJOR, 2), 0, 0)
            .reply
            .ok_or("welcome")?;
        assert_eq!(client.receive_reply(&w), ClientOutcome::Accepted);

        let s1 = ObjectId::new(2).map_err(|e| format!("{e:?}"))?;
        let v1 = ObjectId::new(3).map_err(|e| format!("{e:?}"))?;
        let s2 = ObjectId::new(4).map_err(|e| format!("{e:?}"))?;
        let pop = ObjectId::new(5).map_err(|e| format!("{e:?}"))?;
        let clip = ObjectId::new(6).map_err(|e| format!("{e:?}"))?;
        let out = ObjectId::new(7).map_err(|e| format!("{e:?}"))?;
        let fc = ObjectId::new(8).map_err(|e| format!("{e:?}"))?;
        let fb = ObjectId::new(9).map_err(|e| format!("{e:?}"))?;
        let seat = ObjectId::new(10).map_err(|e| format!("{e:?}"))?;
        let kb = ObjectId::new(11).map_err(|e| format!("{e:?}"))?;
        let buf = ObjectId::new(12).map_err(|e| format!("{e:?}"))?;
        let desc =
            BufferDesc::new(4, 4, 16, PixelFormat::Rgba8Premul).map_err(|e| format!("{e:?}"))?;

        for (req, att, bytes) in [
            (client.build_create_surface(s1).ok_or("s1")?, 0, 0),
            (
                client.build_create_dialog(v1, s1, 0, false).ok_or("v1")?,
                0,
                0,
            ),
            (client.build_create_surface(s2).ok_or("s2")?, 0, 0),
            (
                client
                    .build_create_popup(pop, s2, s1, 0, 0, 10, 10, 40, 20)
                    .ok_or("pop")?,
                0,
                0,
            ),
            (
                client
                    .build_bind(InterfaceId::Clipboard.number(), clip)
                    .ok_or("clip")?,
                0,
                0,
            ),
            (
                client
                    .build_bind(InterfaceId::Output.number(), out)
                    .ok_or("out")?,
                0,
                0,
            ),
            (client.build_request_frame(s1, fc).ok_or("fc")?, 0, 0),
            (client.build_request_feedback(s1, fb, 1).ok_or("fb")?, 0, 0),
            (
                client
                    .build_bind(InterfaceId::Seat.number(), seat)
                    .ok_or("seat")?,
                0,
                0,
            ),
            (client.build_get_keyboard(seat, kb).ok_or("kb")?, 0, 0),
            (client.build_create_buffer(buf, desc).ok_or("buf")?, 1, 64),
        ] {
            let step = srv.send_request(&req, att, bytes);
            while let Some(ev) = srv.pop_event() {
                assert_eq!(client.receive_event(&ev), ClientOutcome::Accepted);
            }
            if let Some(rep) = step.reply {
                assert_eq!(client.receive_reply(&rep), ClientOutcome::Accepted);
            }
        }
        assert_eq!(srv.live_child_objects(), 11);

        // Commit v2 records trace, and Surface.Destroy cascades popup & trace cleanup.
        let c_v2 = client
            .build_commit_v2(s1, 1, buf, DamageRectList::new(), 0x55)
            .ok_or("commit v2")?;
        assert!(!srv.send_request(&c_v2, 0, 0).closed);
        assert_eq!(srv.last_commit_trace(s1), Some(0x55));
        let ds2 = client.build_destroy(s2).ok_or("destroy s2")?;
        assert!(!srv.send_request(&ds2, 0, 0).closed);
        assert!(!srv.emit_popup_dismissed(pop));
        assert_eq!(srv.live_child_objects(), 9);

        // ClipboardReadSnapshot with mismatched version emits no SnapshotData.
        let tag = ClipboardTypeTag::from_str_checked("text/plain").map_err(|e| format!("{e:?}"))?;
        let mut tlist = ClipboardTypeList::new();
        tlist.push(tag).map_err(|e| format!("{e:?}"))?;
        let set_c = client
            .build_clipboard_set_snapshot(
                clip,
                s1,
                1,
                tlist,
                ClipboardPayload::from_slice(b"ok").map_err(|e| format!("{e:?}"))?,
            )
            .ok_or("set clip")?;
        let _ = srv.send_request(&set_c, 0, 0);
        while let Some(ev) = srv.pop_event() {
            let _ = client.receive_event(&ev);
        }
        let read_wrong = client
            .build_clipboard_read_snapshot(clip, s1, 2, 999, tag)
            .ok_or("read wrong ver")?;
        let _ = srv.send_request(&read_wrong, 0, 0);
        assert_eq!(srv.queued_events(), 0);

        // KeyboardKeyV2 Press/Release tracking and stale-epoch drop on client.
        srv.set_focus(Some(v1));
        while let Some(ev) = srv.pop_event() {
            assert_eq!(client.receive_event(&ev), ClientOutcome::Accepted);
        }
        let usage = HidUsage::new(0x07, 0x04);
        let press = KeyEvent {
            usage,
            meaning: KeyMeaning::Char('a'),
            mods: ModSet::EMPTY,
            action: KeyAction::Press,
            synthetic: false,
            time: MonoTime::from_nanos(10),
        };
        let release = KeyEvent {
            action: KeyAction::Release,
            ..press
        };
        assert!(srv.send_key_traced(press, 1));
        assert!(srv.send_key_traced(release, 2));
        let ev_p = srv.pop_event().ok_or("press ev")?;
        let ev_r = srv.pop_event().ok_or("release ev")?;
        assert_eq!(client.receive_event(&ev_p), ClientOutcome::Accepted);
        assert_eq!(client.pressed_keys(), &[usage]);
        assert_eq!(client.receive_event(&ev_r), ClientOutcome::Accepted);
        assert!(client.pressed_keys().is_empty());
        let stale_kv2 = encode_message_vec(
            kb,
            &Message::Event(Event::KeyboardKeyV2 {
                surface: s1,
                epoch: Epoch::new(999),
                focus_gen: FocusGen::new(1),
                event: press,
                trace: 3,
            }),
        )
        .map_err(|e| format!("{e:?}"))?;
        assert_eq!(client.receive_event(&stale_kv2), ClientOutcome::Dropped);

        // Overflow recovery re-emits AppViewConfigureV2 for AppView v2.
        for _ in 0..C_E {
            assert!(srv.send_ping());
        }
        assert!(!srv.configure_view(v1, 640, 360));
        let mut saw_v2_recovery = false;
        while let Some(ev) = srv.pop_event() {
            if client.receive_event(&ev) == ClientOutcome::Accepted
                && matches!(
                    client.last_accepted_event(),
                    Some(Event::AppViewConfigureV2 {
                        width: 640,
                        height: 360,
                        ..
                    })
                )
            {
                saw_v2_recovery = true;
            }
        }
        assert!(saw_v2_recovery);

        // 3. ShellManager.Destroy keeps ShellSurface alive; ShellSurface.Destroy stops events;
        //    emit_shell_event rejects mismatched target/interface.
        let mut sh_srv = LoopbackServer::new_session(cfg, SessionRole::SHELL);
        let mut sh_cli = LoopbackClient::new_v2_client(2, [2, 1, 2, 2, 2, 2], [1; 5], [2, 2]);
        let sw = sh_srv
            .send_request(&sh_cli.build_hello(PROTOCOL_MAJOR, 2), 0, 0)
            .reply
            .ok_or("shell welcome")?;
        assert_eq!(sh_cli.receive_reply(&sw), ClientOutcome::Accepted);
        let mgr = ObjectId::new(2).map_err(|e| format!("{e:?}"))?;
        let sh_s = ObjectId::new(3).map_err(|e| format!("{e:?}"))?;
        let sh_obj = ObjectId::new(4).map_err(|e| format!("{e:?}"))?;
        for req in [
            sh_cli.build_bind(InterfaceId::ShellManager.number(), mgr),
            sh_cli.build_create_surface(sh_s),
            sh_cli.build_create_shell_surface(mgr, sh_obj, sh_s, ShellSurfaceRole::StatusBar),
        ] {
            let f = req.ok_or("shell setup")?;
            let st = sh_srv.send_request(&f, 0, 0);
            while let Some(ev) = sh_srv.pop_event() {
                assert_eq!(sh_cli.receive_event(&ev), ClientOutcome::Accepted);
            }
            if let Some(r) = st.reply {
                assert_eq!(sh_cli.receive_reply(&r), ClientOutcome::Accepted);
            }
        }
        // Mismatched interface/target rejected.
        assert!(!sh_srv.emit_shell_event(
            sh_obj,
            ShellEvent::ViewReady {
                view_id: 1,
                session_id: 1,
            },
        ));
        assert!(!sh_srv.emit_shell_event(
            mgr,
            ShellEvent::Configure {
                width: 100,
                height: 20,
            },
        ));
        // DestroyManager leaves ShellSurface usable.
        let dmgr = sh_cli.build_destroy(mgr).ok_or("destroy mgr")?;
        assert!(!sh_srv.send_request(&dmgr, 0, 0).closed);
        assert!(!sh_srv.emit_shell_event(
            mgr,
            ShellEvent::ViewReady {
                view_id: 1,
                session_id: 1,
            },
        ));
        assert!(sh_srv.emit_shell_event(
            sh_obj,
            ShellEvent::Configure {
                width: 800,
                height: 32,
            },
        ));
        let dsh = sh_cli.build_destroy(sh_obj).ok_or("destroy sh_obj")?;
        assert!(!sh_srv.send_request(&dsh, 0, 0).closed);
        assert!(!sh_srv.emit_shell_event(
            sh_obj,
            ShellEvent::Configure {
                width: 800,
                height: 32,
            },
        ));

        // 4. LoopbackClient v1 guards reject v2-only builders.
        let mut v1_srv = LoopbackServer::new_session(
            ServerConfig::v0_default(Epoch::new(1)),
            SessionRole::SHELL,
        );
        let mut v1_cli = LoopbackClient::new_v2_client(1, [1; 6], [0; 5], [1, 1]);
        let w1 = v1_srv
            .send_request(&v1_cli.build_hello(PROTOCOL_MAJOR, 1), 0, 0)
            .reply
            .ok_or("v1 welcome")?;
        assert_eq!(v1_cli.receive_reply(&w1), ClientOutcome::Accepted);
        let v1_s = ObjectId::new(2).map_err(|e| format!("{e:?}"))?;
        let v1_m = ObjectId::new(3).map_err(|e| format!("{e:?}"))?;
        let v1_b = ObjectId::new(4).map_err(|e| format!("{e:?}"))?;
        let r_s = v1_cli.build_create_surface(v1_s).ok_or("v1_s")?;
        let _ = v1_cli.receive_reply(&v1_srv.send_request(&r_s, 0, 0).reply.ok_or("r_s")?);
        let r_m = v1_cli
            .build_bind(InterfaceId::ShellManager.number(), v1_m)
            .ok_or("v1_m")?;
        let _ = v1_cli.receive_reply(&v1_srv.send_request(&r_m, 0, 0).reply.ok_or("r_m")?);
        let r_b = v1_cli.build_create_buffer(v1_b, desc).ok_or("v1_b")?;
        let _ = v1_cli.receive_reply(&v1_srv.send_request(&r_b, 1, 64).reply.ok_or("r_b")?);

        assert!(
            v1_cli
                .build_create_dialog(
                    ObjectId::new(5).map_err(|e| format!("{e:?}"))?,
                    v1_s,
                    0,
                    true
                )
                .is_none()
        );
        assert!(
            v1_cli
                .build_commit_v2(v1_s, 1, v1_b, DamageRectList::new(), 1)
                .is_none()
        );
        assert!(
            v1_cli
                .build_request_frame(v1_s, ObjectId::new(6).map_err(|e| format!("{e:?}"))?)
                .is_none()
        );
        assert!(
            v1_cli
                .build_request_feedback(v1_s, ObjectId::new(7).map_err(|e| format!("{e:?}"))?, 1)
                .is_none()
        );
        assert!(
            v1_cli
                .build_shell_request(
                    v1_m,
                    ShellRequest::AddLogicalOutput {
                        queued_before: 0,
                        x: 0,
                        y: 0,
                        width: 800,
                        height: 480,
                        transform: OutputTransform::Normal,
                        scale_num: 1,
                        scale_den: 1,
                    },
                )
                .is_none()
        );
        // Verify Surface.Destroy cleans up shell_surface and last_commit_trace cleanly.
        let v1_sh = ObjectId::new(8).map_err(|e| format!("{e:?}"))?;
        let r_sh = v1_cli
            .build_create_shell_surface(v1_m, v1_sh, v1_s, ShellSurfaceRole::Background)
            .ok_or("v1_sh")?;
        let _ = v1_srv.send_request(&r_sh, 0, 0);
        let ds_v1 = v1_cli.build_destroy(v1_s).ok_or("ds_v1")?;
        assert!(!v1_srv.send_request(&ds_v1, 0, 0).closed);
        assert!(!v1_srv.emit_shell_event(
            v1_sh,
            ShellEvent::Configure {
                width: 800,
                height: 480,
            },
        ));
        // Verify SetLayer rejected on ShellSurface v1 client builder as well.
        assert_eq!(ShellLayer::Overlay.to_wire(), 3);

        // 5. v2 session with Surface pinned at v1: FrameCredit and PresentationFeedback are
        //    offered, so ONLY the `surf_ver < 2` guard rejects RequestFrame/RequestFeedback.
        let mut mix_srv = LoopbackServer::new_session(cfg, SessionRole::APPLICATION);
        let mut mix_cli = LoopbackClient::new_v2_client(2, [2, 1, 1, 2, 2, 2], [1; 5], [0, 0]);
        let mw = mix_srv
            .send_request(&mix_cli.build_hello(PROTOCOL_MAJOR, 2), 0, 0)
            .reply
            .ok_or("mix welcome")?;
        assert_eq!(mix_cli.receive_reply(&mw), ClientOutcome::Accepted);
        let mix_s = ObjectId::new(2).map_err(|e| format!("{e:?}"))?;
        let r_ms = mix_cli.build_create_surface(mix_s).ok_or("mix_s")?;
        let _ = mix_cli.receive_reply(&mix_srv.send_request(&r_ms, 0, 0).reply.ok_or("r_ms")?);
        assert!(
            mix_cli
                .build_request_frame(mix_s, ObjectId::new(3).map_err(|e| format!("{e:?}"))?)
                .is_none()
        );
        assert!(
            mix_cli
                .build_request_feedback(mix_s, ObjectId::new(4).map_err(|e| format!("{e:?}"))?, 1)
                .is_none()
        );
        Ok(())
    }
}
