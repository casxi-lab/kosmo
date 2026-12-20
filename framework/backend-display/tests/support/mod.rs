//! In-process protocol peer over [`ChannelServerEnd`] and defective backend
//! wrappers for running the `kosmo-platform` conformance suite (requirements
//! 1 through 16, 23, 24, and 26) against [`DisplayBackend<ChannelTransport>`].

#![allow(
    dead_code,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "shared test support peer and conformance defective wrapper"
)]

use std::collections::BTreeMap;
#[cfg(feature = "test-hooks")]
use std::collections::{BTreeSet, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use kosmo_backend_display::DisplayBackend;
use kosmo_client::{ChannelServerEnd, ChannelServerMemory, ChannelTransport};
#[cfg(feature = "test-hooks")]
use kosmo_platform::accesskit::{NodeId, TreeId, TreeUpdate};
#[cfg(feature = "test-hooks")]
use kosmo_platform::{
    AccessibilitySink, AccessibilityTree, Capabilities, ClipboardData, ClipboardPort,
    ClipboardSnapshot, Clock, EventSource, FaultPort, MAX_EVENTS_PER_WAIT, MAX_RECTS_PER_PRESENT,
    PixelBufferMut, Platform, PlatformError, PlatformEvent, PlatformTestHooks, Presenter, ReadBack,
    ResourceProvider, SurfaceId, SurfacePort, SurfaceRequest, WaitEnd,
};
use kosmo_platform::{PlatformCaps, ResourceId};
use kosmo_proto::{
    ClipboardPayload, ClipboardTypeList, Event, FormatSet, InterfaceId, InterfaceList,
    InterfaceOffer, MAX_FRAME_V2, ObjectId, ObjectTable, OutputTransform, ReplyStatus, Request,
    ShellEvent, ShellRequest, decode_request, encode_event,
};
#[cfg(feature = "test-hooks")]
use kosmo_testkit::conformance::Setup;
#[cfg(feature = "test-hooks")]
use kosmo_types::{BufferDesc, DamageRect};
use kosmo_types::{Epoch, FocusGen, MonoTime};

const MOCK_FRAME_INTERVAL_NS: u64 = 16_666_667;
const MOCK_MAX_CREDITS: u32 = 2;

struct MockPeer {
    table: ObjectTable,
    clock: Arc<AtomicU64>,
    formats: FormatSet,
    output_width: u32,
    output_height: u32,
    advertise_shell_manager: bool,
    keyboard: Option<ObjectId>,
    next_focus_gen: u64,
    clipboard_version: u64,
    clipboard_types: ClipboardTypeList,
    clipboard_payload: ClipboardPayload,
    has_clipboard: bool,
    buffers: BTreeMap<ObjectId, (ChannelServerMemory, usize)>,
    frame_credits: BTreeMap<ObjectId, ObjectId>,
    surface_credits: BTreeMap<ObjectId, u32>,
    feedbacks: BTreeMap<(ObjectId, u64), ObjectId>,
    popups: BTreeMap<ObjectId, ObjectId>,
    next_configure_serial: u32,
    last_frame_target: u64,
}

impl MockPeer {
    fn new(caps: &PlatformCaps, clock: Arc<AtomicU64>, advertise_shell_manager: bool) -> Self {
        let mut formats = FormatSet::EMPTY;
        for &fmt in caps.formats() {
            formats = formats.with(fmt);
        }
        Self {
            table: ObjectTable::with_session(1).expect("initial object table"),
            clock,
            formats,
            output_width: caps.output().width(),
            output_height: caps.output().height(),
            advertise_shell_manager,
            keyboard: None,
            next_focus_gen: 1,
            clipboard_version: 0,
            clipboard_types: ClipboardTypeList::new(),
            clipboard_payload: ClipboardPayload::EMPTY,
            has_clipboard: false,
            buffers: BTreeMap::new(),
            frame_credits: BTreeMap::new(),
            surface_credits: BTreeMap::new(),
            feedbacks: BTreeMap::new(),
            popups: BTreeMap::new(),
            next_configure_serial: 1,
            last_frame_target: 0,
        }
    }

    fn emit_vblank_for_starved(&mut self, srv: &mut ChannelServerEnd) {
        let now = self.clock.load(Ordering::Relaxed);
        let credits: Vec<(ObjectId, ObjectId)> = self
            .frame_credits
            .iter()
            .map(|(&credit_id, &surf_id)| (credit_id, surf_id))
            .collect();
        for (credit_id, surf_id) in credits {
            let balance = self.surface_credits.entry(surf_id).or_insert(0);
            if *balance < MOCK_MAX_CREDITS {
                *balance += 1;
                let target_time = now
                    .saturating_add(MOCK_FRAME_INTERVAL_NS)
                    .max(self.last_frame_target);
                self.last_frame_target = target_time;
                Self::post_event(
                    srv,
                    credit_id,
                    &Event::FrameCredit {
                        target_time,
                        interval_ns: MOCK_FRAME_INTERVAL_NS,
                    },
                );
            }
        }
    }

    fn send_reply(srv: &mut ChannelServerEnd, object: ObjectId, event: &Event) {
        let mut rep = [0_u8; MAX_FRAME_V2];
        let n = encode_event(object, event, &mut rep).expect("encode reply");
        srv.reply(&rep[..n]).expect("send reply");
    }

    fn post_event(srv: &mut ChannelServerEnd, object: ObjectId, event: &Event) {
        let mut ev = [0_u8; MAX_FRAME_V2];
        let n = encode_event(object, event, &mut ev).expect("encode event");
        srv.post(&ev[..n]).expect("post event");
    }

    fn step(&mut self, srv: &mut ChannelServerEnd) {
        let mut frame = [0_u8; MAX_FRAME_V2];

        // Drain queued requests first to match `queued_before` ordering.
        while let Some(len) = srv.take_queued(&mut frame) {
            let decoded = decode_request(&frame[..len], &self.table).expect("decode queued");
            match decoded.request {
                Request::SurfaceCommit { seq, buffer, .. } => {
                    if let Some((mem, byte_len)) = self.buffers.get(&buffer) {
                        let mut scratch = vec![0_u8; *byte_len];
                        srv.read_memory(mem, &mut scratch)
                            .expect("read committed client memory");
                    }
                    Self::post_event(srv, buffer, &Event::BufferReleased { commit_seq: seq });
                }
                Request::SurfaceCommitV2 {
                    seq, buffer, trace, ..
                } => {
                    if let Some((mem, byte_len)) = self.buffers.get(&buffer) {
                        let mut scratch = vec![0_u8; *byte_len];
                        srv.read_memory(mem, &mut scratch)
                            .expect("read committed client memory");
                    }
                    // Non-input paced commits consume one credit; input-traced commits do not.
                    if trace == 0
                        && let Some(bal) = self.surface_credits.get_mut(&decoded.object)
                    {
                        *bal = bal.saturating_sub(1);
                    }
                    Self::post_event(srv, buffer, &Event::BufferReleased { commit_seq: seq });
                    if let Some(fb_id) = self.feedbacks.remove(&(decoded.object, seq)) {
                        let _ = self.table.remove(fb_id);
                        let now = self.clock.load(Ordering::Relaxed);
                        Self::post_event(
                            srv,
                            fb_id,
                            &Event::PresentationPresented {
                                commit_seq: seq,
                                time: now,
                                trace,
                            },
                        );
                    }
                }
                Request::BufferDestroy => {
                    let _ = self.table.remove(decoded.object);
                    if let Some((mem, _)) = self.buffers.remove(&decoded.object) {
                        srv.drop_memory(mem);
                    }
                }
                Request::SurfaceDestroy => {
                    let _ = self.table.remove(decoded.object);
                    let dismissed_popups: Vec<ObjectId> = self
                        .popups
                        .iter()
                        .filter_map(|(&pop, &parent)| (parent == decoded.object).then_some(pop))
                        .collect();
                    for pop in dismissed_popups {
                        Self::post_event(srv, pop, &Event::PopupDismissed);
                    }
                    self.frame_credits.retain(|&fc, &mut surf| {
                        if surf == decoded.object {
                            let _ = self.table.remove(fc);
                            false
                        } else {
                            true
                        }
                    });
                    self.surface_credits.remove(&decoded.object);
                    let retired: Vec<((ObjectId, u64), ObjectId)> = self
                        .feedbacks
                        .iter()
                        .filter(|((surf, _), _)| *surf == decoded.object)
                        .map(|(&k, &v)| (k, v))
                        .collect();
                    for ((_, commit_seq), fb_id) in retired {
                        self.feedbacks.remove(&(decoded.object, commit_seq));
                        let _ = self.table.remove(fb_id);
                        Self::post_event(
                            srv,
                            fb_id,
                            &Event::PresentationDiscarded {
                                commit_seq,
                                trace: 0,
                            },
                        );
                    }
                }
                Request::PresentationFeedbackDestroy => {
                    let _ = self.table.remove(decoded.object);
                    self.feedbacks.retain(|_, &mut fb| fb != decoded.object);
                }
                Request::FrameCreditDestroy => {
                    let _ = self.table.remove(decoded.object);
                    if let Some(surf) = self.frame_credits.remove(&decoded.object)
                        && !self.frame_credits.values().any(|&s| s == surf)
                    {
                        self.surface_credits.remove(&surf);
                    }
                }
                Request::KeyboardDestroy => {
                    let _ = self.table.remove(decoded.object);
                    if self.keyboard == Some(decoded.object) {
                        self.keyboard = None;
                    }
                }
                Request::AppViewDestroy
                | Request::SeatDestroy
                | Request::OutputDestroy
                | Request::ClipboardDestroy
                | Request::Shell(ShellRequest::DestroySurface | ShellRequest::DestroyManager) => {
                    let _ = self.table.remove(decoded.object);
                }
                Request::PopupDestroy => {
                    let _ = self.table.remove(decoded.object);
                    self.popups.remove(&decoded.object);
                }
                Request::AppViewAckConfigure { .. } | Request::Pong { .. } => {}
                other => panic!("unexpected queued request in conformance peer: {other:?}"),
            }
        }

        while let Some((len, mem)) = srv.take_call(&mut frame) {
            let decoded = decode_request(&frame[..len], &self.table).expect("decode call");
            match decoded.request {
                Request::Hello {
                    session_version, ..
                } => {
                    let negotiated = session_version.min(2);
                    self.table =
                        ObjectTable::with_session(negotiated).expect("negotiated object table");
                    let mut interfaces = InterfaceList::new();
                    let _ = interfaces.push(InterfaceOffer {
                        interface: InterfaceId::Seat,
                        version: negotiated,
                    });
                    if negotiated >= 2 {
                        let _ = interfaces.push(InterfaceOffer {
                            interface: InterfaceId::Output,
                            version: 1,
                        });
                        let _ = interfaces.push(InterfaceOffer {
                            interface: InterfaceId::Clipboard,
                            version: 1,
                        });
                        if self.advertise_shell_manager {
                            let _ = interfaces.push(InterfaceOffer {
                                interface: InterfaceId::ShellManager,
                                version: 2,
                            });
                        }
                    }
                    Self::send_reply(
                        srv,
                        ObjectId::SESSION,
                        &Event::Welcome {
                            epoch: Epoch::new(1),
                            formats: self.formats,
                            output_width: self.output_width,
                            output_height: self.output_height,
                            session_version: negotiated,
                            interfaces,
                        },
                    );
                }
                Request::Bind {
                    interface,
                    version,
                    new_id,
                    ..
                } => {
                    let iface = InterfaceId::from_raw(interface).expect("known interface");
                    self.table
                        .insert_client(new_id, iface, version)
                        .expect("insert bound global");
                    Self::send_reply(
                        srv,
                        ObjectId::SESSION,
                        &Event::Reply {
                            status: ReplyStatus::Ok,
                            detail: 0,
                        },
                    );
                    if iface == InterfaceId::Output {
                        Self::post_event(
                            srv,
                            new_id,
                            &Event::OutputGeometry {
                                output_id: 0,
                                x: 0,
                                y: 0,
                                logical_width: self.output_width,
                                logical_height: self.output_height,
                                transform: OutputTransform::Normal,
                                scale_num: 1,
                                scale_den: 1,
                            },
                        );
                        Self::post_event(
                            srv,
                            new_id,
                            &Event::OutputModeChanged {
                                output_id: 0,
                                logical_width: self.output_width,
                                logical_height: self.output_height,
                                refresh_millihz: 60_000,
                            },
                        );
                        Self::post_event(srv, new_id, &Event::OutputDone { output_id: 0 });
                    }
                }
                Request::SeatGetKeyboard {
                    new_id, version, ..
                } => {
                    self.table
                        .insert_client(new_id, InterfaceId::Keyboard, version)
                        .expect("insert keyboard");
                    self.keyboard = Some(new_id);
                    Self::send_reply(
                        srv,
                        ObjectId::SESSION,
                        &Event::Reply {
                            status: ReplyStatus::Ok,
                            detail: 0,
                        },
                    );
                }
                Request::CreateBuffer {
                    new_id,
                    version,
                    height,
                    stride,
                    ..
                } => {
                    let server_mem = mem.expect("CreateBuffer attaches shared memory");
                    let byte_len = usize::try_from(u64::from(stride) * u64::from(height))
                        .expect("buffer byte length");
                    self.table
                        .insert_client(new_id, InterfaceId::Buffer, version)
                        .expect("insert buffer");
                    self.buffers.insert(new_id, (server_mem, byte_len));
                    Self::send_reply(
                        srv,
                        ObjectId::SESSION,
                        &Event::Reply {
                            status: ReplyStatus::Ok,
                            detail: 0,
                        },
                    );
                }
                Request::CreateSurface {
                    new_id, version, ..
                } => {
                    self.table
                        .insert_client(new_id, InterfaceId::Surface, version)
                        .expect("insert surface");
                    Self::send_reply(
                        srv,
                        ObjectId::SESSION,
                        &Event::Reply {
                            status: ReplyStatus::Ok,
                            detail: 0,
                        },
                    );
                }
                Request::CreateAppView {
                    new_id,
                    version,
                    surface,
                    ..
                } => {
                    self.table
                        .insert_client(new_id, InterfaceId::AppView, version)
                        .expect("insert app view");
                    Self::send_reply(
                        srv,
                        ObjectId::SESSION,
                        &Event::Reply {
                            status: ReplyStatus::Ok,
                            detail: 0,
                        },
                    );
                    Self::post_event(
                        srv,
                        new_id,
                        &Event::AppViewConfigure {
                            width: self.output_width,
                            height: self.output_height,
                        },
                    );
                    if let Some(kbd) = self.keyboard {
                        let focus_gen = FocusGen::new(self.next_focus_gen);
                        self.next_focus_gen = self.next_focus_gen.saturating_add(1);
                        Self::post_event(
                            srv,
                            kbd,
                            &Event::KeyboardEnter {
                                surface,
                                epoch: Epoch::new(1),
                                focus_gen,
                            },
                        );
                    }
                }
                Request::CreateDialog {
                    new_id, version, ..
                } => {
                    self.table
                        .insert_client(new_id, InterfaceId::AppView, version)
                        .expect("insert dialog view");
                    let serial = self.next_configure_serial;
                    self.next_configure_serial = self.next_configure_serial.saturating_add(1);
                    Self::send_reply(
                        srv,
                        ObjectId::SESSION,
                        &Event::Reply {
                            status: ReplyStatus::Ok,
                            detail: 0,
                        },
                    );
                    Self::post_event(
                        srv,
                        new_id,
                        &Event::AppViewConfigureV2 {
                            width: self.output_width,
                            height: self.output_height,
                            serial,
                        },
                    );
                }
                Request::CreatePopup {
                    new_id,
                    version,
                    parent,
                    anchor_x,
                    anchor_y,
                    width,
                    height,
                    ..
                } => {
                    self.table
                        .insert_client(new_id, InterfaceId::Popup, version)
                        .expect("insert popup");
                    self.popups.insert(new_id, parent);
                    Self::send_reply(
                        srv,
                        ObjectId::SESSION,
                        &Event::Reply {
                            status: ReplyStatus::Ok,
                            detail: 0,
                        },
                    );
                    Self::post_event(
                        srv,
                        new_id,
                        &Event::PopupConfigure {
                            x: anchor_x,
                            y: anchor_y,
                            width,
                            height,
                        },
                    );
                }
                Request::PopupReposition {
                    anchor_x,
                    anchor_y,
                    width,
                    height,
                    ..
                } => {
                    Self::send_reply(
                        srv,
                        ObjectId::SESSION,
                        &Event::Reply {
                            status: ReplyStatus::Ok,
                            detail: 0,
                        },
                    );
                    Self::post_event(
                        srv,
                        decoded.object,
                        &Event::PopupConfigure {
                            x: anchor_x,
                            y: anchor_y,
                            width,
                            height,
                        },
                    );
                }
                Request::Shell(ShellRequest::CreateShellSurface {
                    new_id, version, ..
                }) => {
                    self.table
                        .insert_client(new_id, InterfaceId::ShellSurface, version)
                        .expect("insert shell surface");
                    Self::send_reply(
                        srv,
                        ObjectId::SESSION,
                        &Event::Reply {
                            status: ReplyStatus::Ok,
                            detail: 0,
                        },
                    );
                    Self::post_event(
                        srv,
                        new_id,
                        &Event::Shell(ShellEvent::Configure {
                            width: self.output_width,
                            height: self.output_height,
                        }),
                    );
                }
                Request::Shell(
                    ShellRequest::SetPlacement { .. }
                    | ShellRequest::SetPlacementV2 { .. }
                    | ShellRequest::SetVisible { .. }
                    | ShellRequest::SetLayer { .. }
                    | ShellRequest::ActivateView { .. }
                    | ShellRequest::FocusView { .. }
                    | ShellRequest::RequestStop { .. },
                ) => {
                    Self::send_reply(
                        srv,
                        ObjectId::SESSION,
                        &Event::Reply {
                            status: ReplyStatus::Ok,
                            detail: 0,
                        },
                    );
                }
                Request::SurfaceRequestFrame {
                    new_id, version, ..
                } => {
                    self.table
                        .insert_client(new_id, InterfaceId::FrameCredit, version)
                        .expect("insert frame credit");
                    self.frame_credits.insert(new_id, decoded.object);
                    self.surface_credits.entry(decoded.object).or_insert(0);
                    Self::send_reply(
                        srv,
                        ObjectId::SESSION,
                        &Event::Reply {
                            status: ReplyStatus::Ok,
                            detail: 0,
                        },
                    );
                }
                Request::SurfaceRequestFeedback {
                    new_id,
                    version,
                    commit_seq,
                    ..
                } => {
                    self.table
                        .insert_client(new_id, InterfaceId::PresentationFeedback, version)
                        .expect("insert presentation feedback");
                    self.feedbacks.insert((decoded.object, commit_seq), new_id);
                    Self::send_reply(
                        srv,
                        ObjectId::SESSION,
                        &Event::Reply {
                            status: ReplyStatus::Ok,
                            detail: 0,
                        },
                    );
                }
                Request::ClipboardSetSnapshot { types, payload, .. } => {
                    self.clipboard_version = self.clipboard_version.saturating_add(1);
                    self.clipboard_types = types;
                    self.clipboard_payload = payload;
                    self.has_clipboard = true;
                    Self::post_event(
                        srv,
                        decoded.object,
                        &Event::ClipboardOfferAvailable {
                            version: self.clipboard_version,
                            types: self.clipboard_types,
                        },
                    );
                    Self::send_reply(
                        srv,
                        ObjectId::SESSION,
                        &Event::Reply {
                            status: ReplyStatus::Ok,
                            detail: 0,
                        },
                    );
                }
                Request::ClipboardReadSnapshot {
                    expected_version,
                    wanted_type,
                    ..
                } => {
                    let version_ok =
                        expected_version == 0 || expected_version == self.clipboard_version;
                    if self.has_clipboard
                        && version_ok
                        && self.clipboard_types.as_slice().contains(&wanted_type)
                    {
                        Self::post_event(
                            srv,
                            decoded.object,
                            &Event::ClipboardSnapshotData {
                                version: self.clipboard_version,
                                type_tag: wanted_type,
                                payload: self.clipboard_payload,
                            },
                        );
                    }
                    Self::send_reply(
                        srv,
                        ObjectId::SESSION,
                        &Event::Reply {
                            status: ReplyStatus::Ok,
                            detail: 0,
                        },
                    );
                }
                Request::ClipboardClear { .. } => {
                    self.clipboard_version = self.clipboard_version.saturating_add(1);
                    self.clipboard_types = ClipboardTypeList::new();
                    self.clipboard_payload = ClipboardPayload::EMPTY;
                    self.has_clipboard = false;
                    Self::post_event(
                        srv,
                        decoded.object,
                        &Event::ClipboardOfferAvailable {
                            version: self.clipboard_version,
                            types: ClipboardTypeList::new(),
                        },
                    );
                    Self::send_reply(
                        srv,
                        ObjectId::SESSION,
                        &Event::Reply {
                            status: ReplyStatus::Ok,
                            detail: 0,
                        },
                    );
                }
                other => panic!("unexpected call in conformance peer: {other:?}"),
            }
        }

        // Simulate a deterministic vblank grant for paced surfaces at 0 credits.
        self.emit_vblank_for_starved(srv);
    }
}

/// Builds a [`DisplayBackend<ChannelTransport>`] and its paired
/// [`ChannelServerEnd`] backed by an in-process protocol peer advertising
/// `caps`.
pub fn connected_backend(
    caps: PlatformCaps,
    resources: BTreeMap<ResourceId, Vec<u8>>,
) -> (DisplayBackend<ChannelTransport>, ChannelServerEnd) {
    connected_backend_with_shell(caps, resources, true)
}

pub fn connected_backend_with_shell(
    caps: PlatformCaps,
    resources: BTreeMap<ResourceId, Vec<u8>>,
    advertise_shell_manager: bool,
) -> (DisplayBackend<ChannelTransport>, ChannelServerEnd) {
    let clock = Arc::new(AtomicU64::new(0));
    let transport_clock = Arc::clone(&clock);
    let (mut transport, srv) = ChannelTransport::new_pair(move || {
        MonoTime::from_nanos(transport_clock.load(Ordering::Relaxed))
    });
    let mut peer = MockPeer::new(&caps, Arc::clone(&clock), advertise_shell_manager);
    transport.set_step_hook(move |srv| {
        peer.step(srv);
    });
    let backend = DisplayBackend::from_transport_with_virtual_clock(transport, clock, resources)
        .expect("DisplayBackend handshake succeeds");
    (backend, srv)
}

/// Builds a [`DisplayBackend<ChannelTransport>`] backed by an in-process
/// protocol peer driven over [`ChannelServerEnd`].
#[cfg(feature = "test-hooks")]
pub fn display_backend(setup: &Setup) -> DisplayBackend<ChannelTransport> {
    connected_backend(setup.caps, setup.resources.clone()).0
}

#[cfg(feature = "test-hooks")]
mod defective {
    use super::*;

    /// Wraps [`DisplayBackend<ChannelTransport>`] to inject a single defect
    /// breaking exactly requirement `defect` (1 through 18, or 21 through 26).
    pub struct Defective {
        inner: DisplayBackend<ChannelTransport>,
        defect: usize,
        initial_caps: PlatformCaps,
        spill: VecDeque<PlatformEvent>,
        last_presented: Option<SurfaceId>,
        previous: BTreeMap<SurfaceId, (BufferDesc, Vec<u8>, Vec<DamageRect>)>,
        copies: BTreeMap<SurfaceId, (BufferDesc, Vec<u8>)>,
        trees: BTreeSet<SurfaceId>,
        overflow: VecDeque<PlatformEvent>,
        frame_req_counts: BTreeMap<SurfaceId, usize>,
    }

    impl Defective {
        pub fn new(inner: DisplayBackend<ChannelTransport>, defect: usize) -> Self {
            let initial_caps = inner.caps();
            Self {
                inner,
                defect,
                initial_caps,
                spill: VecDeque::new(),
                last_presented: None,
                previous: BTreeMap::new(),
                copies: BTreeMap::new(),
                trees: BTreeSet::new(),
                overflow: VecDeque::new(),
                frame_req_counts: BTreeMap::new(),
            }
        }

        fn last_nodes_only(&self, s: SurfaceId, mut update: TreeUpdate) -> TreeUpdate {
            let kept = self.inner.a11y_tree(s).ok().flatten();
            let Some(root) = update
                .tree
                .as_ref()
                .map(|info| info.root)
                .or_else(|| kept.map(AccessibilityTree::root))
            else {
                return update;
            };
            let children: Vec<NodeId> = update
                .nodes
                .iter()
                .map(|(id, _)| *id)
                .filter(|id| *id != root)
                .collect();
            if let Some((_, node)) = update.nodes.iter_mut().find(|(id, _)| *id == root) {
                node.set_children(children);
            } else if let Some(mut node) = kept.and_then(|tree| tree.node(root)).cloned() {
                node.set_children(children);
                update.nodes.push((root, node));
            }
            update
        }
    }

    impl Platform for Defective {
        fn shutdown(&mut self) -> Result<(), PlatformError> {
            self.inner.shutdown()
        }
    }

    impl EventSource for Defective {
        fn wait(
            &mut self,
            deadline: Option<MonoTime>,
            out: &mut Vec<PlatformEvent>,
        ) -> Result<WaitEnd, PlatformError> {
            match self.defect {
                1 => {
                    let start = out.len();
                    let end = self.inner.wait(deadline, out)?;
                    let returned = &mut out[start..];
                    let has = |wanted: fn(&PlatformEvent) -> bool| returned.iter().any(wanted);
                    let keys = has(|event| matches!(event, PlatformEvent::Key { .. }));
                    let focus = has(|event| {
                        matches!(
                            event,
                            PlatformEvent::FocusIn { .. } | PlatformEvent::FocusOut { .. }
                        )
                    });
                    if keys && focus {
                        returned.reverse();
                    }
                    Ok(end)
                }
                2 => match self.inner.wait(deadline, out)? {
                    WaitEnd::Deadline => Ok(WaitEnd::Idle),
                    end => Ok(end),
                },
                3 => {
                    let mut events: Vec<PlatformEvent> = self.spill.drain(..).collect();
                    let mut end = self.inner.wait(deadline, &mut events)?;
                    if events.len() >= MAX_EVENTS_PER_WAIT {
                        self.inner.wait(deadline, &mut events)?;
                    }
                    let kept = events.len().min(MAX_EVENTS_PER_WAIT + 1);
                    self.spill.extend(events.drain(kept..));
                    if !events.is_empty() {
                        end = WaitEnd::Events;
                    }
                    out.extend(events);
                    Ok(end)
                }
                4 => {
                    let end = self.inner.wait(deadline, out)?;
                    let later = self.inner.now().saturating_add_nanos(1);
                    self.inner.advance_to(later)?;
                    Ok(end)
                }
                15 => {
                    let start = out.len();
                    let mut end = self.inner.wait(deadline, out)?;
                    while out.len() - start < MAX_EVENTS_PER_WAIT {
                        let Some(event) = self.overflow.pop_front() else {
                            break;
                        };
                        out.push(event);
                        end = WaitEnd::Events;
                    }
                    Ok(end)
                }
                17 => {
                    let start = out.len();
                    let end = self.inner.wait(deadline, out)?;
                    let mut duplicates = Vec::new();
                    for event in &out[start..] {
                        if let PlatformEvent::Frame { surface, hint } = *event {
                            let count = self.frame_req_counts.remove(&surface).unwrap_or(1);
                            for _ in 1..count {
                                duplicates.push(PlatformEvent::Frame { surface, hint });
                            }
                        }
                    }
                    out.extend(duplicates);
                    Ok(end)
                }
                18 => {
                    let start = out.len();
                    let end = self.inner.wait(deadline, out)?;
                    for event in &mut out[start..] {
                        if let PlatformEvent::PresentationFeedback { commit_seq, .. } = event {
                            *commit_seq = 1;
                        }
                    }
                    Ok(end)
                }
                22 => {
                    let start = out.len();
                    let end = self.inner.wait(deadline, out)?;
                    let mut tail = out.split_off(start);
                    tail.retain(|e| !matches!(e, PlatformEvent::SurfaceClosed { .. }));
                    let empty = tail.is_empty();
                    out.extend(tail);
                    Ok(if empty && end == WaitEnd::Events {
                        WaitEnd::Idle
                    } else {
                        end
                    })
                }
                23 => {
                    let start = out.len();
                    let end = self.inner.wait(deadline, out)?;
                    for event in &mut out[start..] {
                        match event {
                            PlatformEvent::Key { stamp, .. }
                            | PlatformEvent::FocusIn { stamp, .. }
                            | PlatformEvent::FocusOut { stamp, .. }
                                if stamp.epoch == Epoch::new(3)
                                    && stamp.generation == FocusGen::new(11) =>
                            {
                                stamp.generation = FocusGen::new(0);
                            }
                            _ => {}
                        }
                    }
                    Ok(end)
                }
                24 => {
                    let start = out.len();
                    let end = self.inner.wait(deadline, out)?;
                    let mut tail = out.split_off(start);
                    tail.retain(|e| !matches!(e, PlatformEvent::SurfaceLost { .. }));
                    let empty = tail.is_empty();
                    out.extend(tail);
                    Ok(if empty && end == WaitEnd::Events {
                        WaitEnd::Idle
                    } else {
                        end
                    })
                }
                _ => self.inner.wait(deadline, out),
            }
        }
    }

    impl Clock for Defective {
        fn now(&self) -> MonoTime {
            self.inner.now()
        }
    }

    impl SurfacePort for Defective {
        fn create_surface(&mut self, req: SurfaceRequest) -> Result<SurfaceId, PlatformError> {
            match (self.defect, self.inner.create_surface(req)) {
                (6, Err(PlatformError::Exhausted))
                    if req.role == kosmo_platform::SurfaceRole::Main =>
                {
                    Ok(SurfaceId::new(u32::MAX))
                }
                (11, Err(PlatformError::Unsupported))
                    if req.format == kosmo_types::PixelFormat::Rgb565 =>
                {
                    let caps = self.inner.caps();
                    let format = *caps.formats().first().ok_or(PlatformError::Unsupported)?;
                    self.inner.create_surface(SurfaceRequest { format, ..req })
                }
                (21, Err(PlatformError::InvalidArgument))
                    if matches!(req.role, kosmo_platform::SurfaceRole::Popup { .. }) =>
                {
                    let kosmo_platform::SurfaceRole::Popup { parent, .. } = req.role else {
                        unreachable!();
                    };
                    let safe_anchor = DamageRect::new(0, 0, 1, 1).expect("1x1 anchor");
                    self.inner.create_surface(SurfaceRequest {
                        role: kosmo_platform::SurfaceRole::Popup {
                            parent,
                            anchor: safe_anchor,
                        },
                        ..req
                    })
                }
                (_, result) => result,
            }
        }

        fn destroy_surface(&mut self, s: SurfaceId) -> Result<(), PlatformError> {
            self.inner.destroy_surface(s)
        }
    }

    impl Presenter for Defective {
        fn buffer(&mut self, s: SurfaceId) -> Result<PixelBufferMut<'_>, PlatformError> {
            if self.defect != 9 {
                return self.inner.buffer(s);
            }
            match self.inner.buffer(s) {
                Ok(buffer) => {
                    self.copies.insert(s, (buffer.desc, buffer.bytes.to_vec()));
                    Ok(buffer)
                }
                Err(PlatformError::Busy) => {
                    let (desc, bytes) = self.copies.get_mut(&s).ok_or(PlatformError::Busy)?;
                    Ok(PixelBufferMut { desc: *desc, bytes })
                }
                Err(error) => Err(error),
            }
        }

        fn present(&mut self, s: SurfaceId, damage: &[DamageRect]) -> Result<(), PlatformError> {
            match self.defect {
                5 => match self.inner.present(s, damage) {
                    Err(PlatformError::StaleHandle) => Ok(()),
                    result => result,
                },
                7 => {
                    self.inner.present(s, damage)?;
                    self.last_presented = Some(s);
                    Ok(())
                }
                8 => {
                    let before = self
                        .inner
                        .read_back(s)?
                        .map(|read| (read.desc, read.bytes.to_vec(), read.damage.to_vec()));
                    self.inner.present(s, damage)?;
                    if let Some(before) = before {
                        self.previous.insert(s, before);
                    }
                    Ok(())
                }
                10 => self
                    .inner
                    .present(s, &damage[..damage.len().min(MAX_RECTS_PER_PRESENT)]),
                _ => self.inner.present(s, damage),
            }
        }

        fn request_frame(&mut self, s: SurfaceId) -> Result<(), PlatformError> {
            let result = self.inner.request_frame(s);
            if self.defect == 17 && result.is_ok() {
                *self.frame_req_counts.entry(s).or_insert(0) += 1;
            }
            result
        }
    }

    impl Capabilities for Defective {
        fn caps(&self) -> PlatformCaps {
            if self.defect == 25 {
                self.initial_caps
            } else {
                self.inner.caps()
            }
        }
    }

    impl ResourceProvider for Defective {
        fn resource(&self, id: ResourceId) -> Result<&[u8], PlatformError> {
            match (self.defect, self.inner.resource(id)) {
                (12, Err(PlatformError::NotFound)) => Ok(&[]),
                (_, result) => result,
            }
        }
    }

    impl AccessibilitySink for Defective {
        fn update(&mut self, s: SurfaceId, update: TreeUpdate) -> Result<(), PlatformError> {
            match self.defect {
                13 => {
                    if let Some(mut whole) = self.inner.a11y_tree(s)?.cloned() {
                        whole.apply(update.clone())?;
                    }
                    let update = if self.trees.contains(&s) {
                        self.last_nodes_only(s, update)
                    } else {
                        update
                    };
                    self.inner.update(s, update)?;
                    self.trees.insert(s);
                    Ok(())
                }
                14 => match self.inner.update(s, update) {
                    Err(PlatformError::Exhausted) => {
                        let tree = self.inner.a11y_tree(s)?;
                        let root = tree.map(|tree| (tree.root(), tree.node(tree.root()).cloned()));
                        if let Some((root, Some(mut node))) = root {
                            node.set_label("changed");
                            self.inner.update(
                                s,
                                TreeUpdate {
                                    nodes: vec![(root, node)],
                                    tree: None,
                                    tree_id: TreeId::ROOT,
                                    focus: root,
                                },
                            )?;
                        }
                        Err(PlatformError::Exhausted)
                    }
                    result => result,
                },
                _ => self.inner.update(s, update),
            }
        }
    }

    impl ClipboardPort for Defective {
        fn set_clipboard(
            &mut self,
            surface: SurfaceId,
            snapshot: ClipboardSnapshot,
        ) -> Result<(), PlatformError> {
            if self.defect == 20 && snapshot.bytes.len() > kosmo_platform::MAX_CLIPBOARD_BYTES {
                let mut truncated = snapshot;
                truncated
                    .bytes
                    .truncate(kosmo_platform::MAX_CLIPBOARD_BYTES);
                return self.inner.set_clipboard(surface, truncated);
            }
            self.inner.set_clipboard(surface, snapshot)
        }

        fn get_clipboard(
            &mut self,
            surface: SurfaceId,
            wanted_type: &str,
        ) -> Result<Option<ClipboardData>, PlatformError> {
            if self.defect == 19 && wanted_type == "TEXT/PLAIN" {
                return self.inner.get_clipboard(surface, "text/plain");
            }
            self.inner.get_clipboard(surface, wanted_type)
        }
    }

    impl PlatformTestHooks for Defective {
        fn inject(&mut self, e: PlatformEvent) -> Result<(), PlatformError> {
            match (self.defect, PlatformTestHooks::inject(&mut self.inner, e)) {
                (15, Err(PlatformError::Exhausted)) => {
                    self.overflow.push_back(e);
                    Ok(())
                }
                (_, result) => result,
            }
        }

        fn advance_to(&mut self, time: MonoTime) -> Result<(), PlatformError> {
            PlatformTestHooks::advance_to(&mut self.inner, time)
        }

        fn read_back(&self, s: SurfaceId) -> Result<Option<ReadBack<'_>>, PlatformError> {
            match self.defect {
                7 => self.inner.read_back(self.last_presented.unwrap_or(s)),
                8 => match self.previous.get(&s) {
                    Some((desc, bytes, damage)) => Ok(Some(ReadBack {
                        desc: *desc,
                        bytes,
                        damage,
                    })),
                    None => self.inner.read_back(s),
                },
                _ => self.inner.read_back(s),
            }
        }

        fn inject_fault(
            &mut self,
            port: FaultPort,
            error: PlatformError,
        ) -> Result<(), PlatformError> {
            if self.defect == 16 && port == FaultPort::Wait && error == PlatformError::Disconnected
            {
                return Ok(());
            }
            if self.defect == 26
                && matches!(
                    port,
                    FaultPort::RequestFrame | FaultPort::SetClipboard | FaultPort::GetClipboard
                )
            {
                return Ok(());
            }
            self.inner.inject_fault(port, error)
        }

        fn a11y_tree(&self, s: SurfaceId) -> Result<Option<&AccessibilityTree>, PlatformError> {
            self.inner.a11y_tree(s)
        }
    }
}

#[cfg(feature = "test-hooks")]
pub use defective::Defective;
