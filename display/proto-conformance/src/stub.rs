//! In-memory loopback server and client protocol stubs for conformance self-testing.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use kosmo_proto::{
    C_E, DamageRectList, DecodedEvent, Direction, DispatchOutcome, Event, FrameHeader, InterfaceId,
    InterfaceList, MAX_DAMAGE, Message, ObjectId, ObjectTable, ReplyStatus, Request, ServerConfig,
    SessionNegotiator, SessionPhase, SessionRole, ViolationReason, decode_event, decode_request,
    decode_with_interface, encode_event, encode_message_vec, negotiate_client_version,
};
use kosmo_types::{BufferDesc, Epoch, FocusGen, HidUsage, KeyAction, KeyEvent};

use crate::harness::{ClientConformance, ClientOutcome, ServerConformance, ServerStep};

#[derive(Clone, Debug)]
struct PendingCommit {
    seq: u64,
    buffer: ObjectId,
    damage: DamageRectList,
}

#[derive(Clone, Debug)]
struct SurfaceInfo {
    view: Option<ObjectId>,
    pending: Option<PendingCommit>,
}

#[derive(Clone, Copy, Debug)]
struct ViewInfo {
    surface: ObjectId,
    width: u32,
    height: u32,
    copy_bytes: u64,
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
    overflow_lost_configures: BTreeSet<ObjectId>,
}

impl LoopbackServer {
    fn encode_event_frame(object: ObjectId, event: &Event) -> Vec<u8> {
        let mut buf = [0u8; kosmo_proto::MAX_FRAME];
        match encode_event(object, event, &mut buf) {
            Ok(len) => buf.get(..len).unwrap_or(&[]).to_vec(),
            Err(_) => Vec::new(),
        }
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

        // Probe byte quotas that include view private copies before committing CreateBuffer/CreateAppView.
        if self.negotiator.phase() == SessionPhase::Established {
            if let Request::CreateAppView { .. } = request {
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
                    self.apply_accepted_call(request);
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

    fn apply_accepted_call(&mut self, request: Request) {
        match request {
            Request::Bind {
                interface, new_id, ..
            } if interface == InterfaceId::Seat.number() => {
                self.seat = Some(new_id);
            }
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
                        pending: None,
                    },
                );
            }
            Request::CreateAppView {
                new_id, surface, ..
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
                    },
                );
                if let Some(surf) = self.surfaces.get_mut(&surface) {
                    surf.view = Some(new_id);
                }
                // Queue initial AppView.Configure before returning Reply.
                let _ = self.enqueue_ordinary(
                    new_id,
                    Event::AppViewConfigure {
                        width: self.config.output_width,
                        height: self.config.output_height,
                    },
                    Some(new_id),
                );
            }
            Request::SeatGetKeyboard { new_id, .. } => {
                self.keyboard = Some(new_id);
                if let Some(focused) = self.focus_view
                    && self.views.contains_key(&focused)
                {
                    self.emit_enter_for_view(focused);
                }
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
            Request::SurfaceDestroy => {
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
            Request::SeatDestroy => {
                self.seat = None;
                self.keyboard = None;
                self.pressed_keys.clear();
            }
            Request::KeyboardDestroy => {
                self.keyboard = None;
                self.pressed_keys.clear();
            }
            _ => {}
        }
    }
}

impl ServerConformance for LoopbackServer {
    fn new_session(config: ServerConfig, role: SessionRole) -> Self {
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
            overflow_lost_configures: BTreeSet::new(),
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
                    let _ = self.enqueue_ordinary(
                        view_id,
                        Event::AppViewConfigure {
                            width: view.width,
                            height: view.height,
                        },
                        Some(view_id),
                    );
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
                let _ = self.enqueue_ordinary(
                    kb,
                    Event::KeyboardKey {
                        surface: old_view.surface,
                        epoch: self.config.epoch,
                        focus_gen: self.focus_gen,
                        event: key,
                    },
                    None,
                );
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

/// Reference in-memory client protocol state machine for conformance self-testing.
#[derive(Clone, Debug)]
pub struct LoopbackClient {
    max_session_version: u32,
    max_versions: [u32; 6],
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
    view_surfaces: BTreeMap<ObjectId, ObjectId>,
    live_surfaces: BTreeSet<ObjectId>,
    live_keyboards: BTreeSet<ObjectId>,
    focused_surface: Option<ObjectId>,
    pressed_keys: Vec<HidUsage>,
    accepted_keyboard_events: usize,
    last_accepted_event: Option<Event>,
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
            InterfaceId::EmbeddedView
            | InterfaceId::Pointer
            | InterfaceId::Touch
            | InterfaceId::TextInput
            | InterfaceId::ImeSession
            | InterfaceId::Popup
            | InterfaceId::Clipboard
            | InterfaceId::Output
            | InterfaceId::FrameCredit
            | InterfaceId::PresentationFeedback
            | InterfaceId::Capture
            | InterfaceId::ShellManager
            | InterfaceId::ShellSurface => 0,
        }
    }

    fn negotiated_version(&self, iface: InterfaceId) -> Option<u32> {
        let offered = self.offered_interfaces.version_of(iface)?;
        negotiate_client_version(self.client_max_for(iface), offered)
    }

    fn record_pending_object(&mut self, new_id: ObjectId, iface: InterfaceId, ver: u32) -> bool {
        if self.table.insert_client(new_id, iface, ver).is_err() {
            return false;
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
        Self {
            max_session_version,
            max_versions,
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
            view_surfaces: BTreeMap::new(),
            live_surfaces: BTreeSet::new(),
            live_keyboards: BTreeSet::new(),
            focused_surface: None,
            pressed_keys: Vec::new(),
            accepted_keyboard_events: 0,
            last_accepted_event: None,
        }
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
            InterfaceId::ShellManager => Request::Shell(kosmo_proto::ShellRequest::DestroyManager),
            InterfaceId::ShellSurface => Request::Shell(kosmo_proto::ShellRequest::DestroySurface),
            InterfaceId::Session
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
                self.welcome_epoch = Some(epoch);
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
            Event::Welcome { .. }
            | Event::Reply { .. }
            | Event::SessionLost { .. }
            | Event::AppViewConfigureV2 { .. }
            | Event::SeatCapabilities { .. }
            | Event::KeyboardKeyV2 { .. }
            | Event::PopupConfigure { .. }
            | Event::PopupDismissed
            | Event::ClipboardOfferAvailable { .. }
            | Event::ClipboardSnapshotData { .. }
            | Event::OutputGeometry { .. }
            | Event::OutputModeChanged { .. }
            | Event::OutputRemoved { .. }
            | Event::OutputDone { .. }
            | Event::FrameCredit { .. }
            | Event::PresentationPresented { .. }
            | Event::PresentationDiscarded { .. }
            | Event::Shell(_)
            | Event::Reserved(_) => ClientOutcome::Dropped,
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
}
