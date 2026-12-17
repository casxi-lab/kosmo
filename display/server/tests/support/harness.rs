//! Deterministic in-process mock `ServerHost` and protocol helpers for
//! `kosmo-server` golden and trusted-presentation integration tests.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "integration test helpers and assertions"
)]

use std::collections::{BTreeMap, VecDeque};

use kosmo_focus::ReservedKind;
use kosmo_proto::{
    DamageRectList, Direction, Event, InterfaceId, MAX_FRAME, MAX_FRAME_V2, Message, ObjectId,
    PROTOCOL_MAJOR, RawDamageRect, ReplyStatus, Request, ServerConfig, SessionRole, ShellRequest,
    ShellSurfaceRole, decode_with_interface, encode_message,
};
use kosmo_server::{
    Accepted, Call, CommitId, ConnId, CopyFault, CopySource, DEFAULT_CHECK_KEY, DEFAULT_STOP_KEY,
    DEFAULT_SWITCH_KEY, DeviceEpoch, DeviceError, DisplayCapabilities, DisplayDevice, DisplayEvent,
    DisplayInfo, DisplayMode, HostPartsMut, InputDevice, InputDeviceInfo, InputEvent, InputKind,
    LayoutHint, MAX_COMMIT_RECTS, OutputId, OutputInfo, PanelPower, PeerId, PixelFormatSet,
    PolicyTable, ReservedKeyEntry, Scanout, ScanoutId, ScanoutRect, ServerHost, ServerLoop,
    ServerLoopConfig, ServerWaitEnd, SessionTransport, StopError, StopId, StopPort, StopProgress,
    StopReport, StopRequest, TransformSet, TransportError, WindowPolicy,
};
use kosmo_types::{
    BufferDesc, Epoch, HidUsage, InputRecord, KeyState, MonoTime, PixelFormat, RecordBody,
};
use kosmo_wm::FullscreenPolicy;

pub fn oid(raw: u32) -> ObjectId {
    ObjectId::new(raw).expect("non-zero object id")
}

pub fn encode_req(object: ObjectId, req: Request) -> Vec<u8> {
    let mut buf = [0_u8; MAX_FRAME];
    let len = encode_message(object, &Message::Request(req), &mut buf).expect("encode request");
    buf[..len].to_vec()
}

pub fn encode_req_v2(object: ObjectId, req: Request) -> Vec<u8> {
    let mut buf = [0_u8; MAX_FRAME_V2];
    let len = encode_message(object, &Message::Request(req), &mut buf).expect("encode request v2");
    buf[..len].to_vec()
}

pub fn decode_evt(bytes: &[u8], iface: InterfaceId) -> Event {
    let (_, msg) = decode_with_interface(bytes, iface, 1, Direction::Event).expect("decode event");
    match msg {
        Message::Event(evt) => evt,
        other => panic!("expected Event, got {other:?}"),
    }
}

#[derive(Clone)]
struct ScanoutBuf {
    info: Scanout,
    pixels: Vec<u8>,
}

/// Immediate-commit in-process [`DisplayDevice`] capturing committed scanout pixels.
pub struct MockDisplay {
    epoch: DeviceEpoch,
    capabilities: DisplayCapabilities,
    outputs: Vec<OutputInfo>,
    scanouts: BTreeMap<ScanoutId, ScanoutBuf>,
    committed: BTreeMap<OutputId, ScanoutId>,
    events: VecDeque<DisplayEvent>,
    clock_now: MonoTime,
    next_scanout_id: u64,
    next_commit_id: u64,
}

impl MockDisplay {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            epoch: DeviceEpoch::new(1).expect("epoch 1"),
            capabilities: DisplayCapabilities {
                vblank: true,
                released: true,
                max_scanouts: 2,
                panel_power: true,
            },
            outputs: vec![OutputInfo {
                id: OutputId(0),
                mode: DisplayMode {
                    width,
                    height,
                    refresh_mhz: 60_000,
                },
                formats: PixelFormatSet::from_format(PixelFormat::Rgba8Premul),
                transforms: TransformSet::IDENTITY,
            }],
            scanouts: BTreeMap::new(),
            committed: BTreeMap::new(),
            events: VecDeque::new(),
            clock_now: MonoTime::ZERO,
            next_scanout_id: 1,
            next_commit_id: 1,
        }
    }

    pub fn inject_event(&mut self, event: DisplayEvent) {
        self.events.push_back(event);
    }

    pub fn add_output(&mut self, id: OutputId, width: u32, height: u32) {
        self.outputs.push(OutputInfo {
            id,
            mode: DisplayMode {
                width,
                height,
                refresh_mhz: 60_000,
            },
            formats: PixelFormatSet::from_format(PixelFormat::Rgba8Premul),
            transforms: TransformSet::IDENTITY,
        });
    }

    pub fn committed_buffer(&self, output: OutputId) -> Option<(BufferDesc, Vec<u8>)> {
        let id = self.committed.get(&output)?;
        let buf = self.scanouts.get(id)?;
        let desc = BufferDesc::new(
            buf.info.width,
            buf.info.height,
            buf.info.stride,
            buf.info.format,
        )
        .ok()?;
        Some((desc, buf.pixels.clone()))
    }
}

impl DisplayDevice for MockDisplay {
    fn info(&self) -> DisplayInfo {
        DisplayInfo {
            epoch: self.epoch,
            capabilities: self.capabilities,
            outputs: self.outputs.clone(),
        }
    }

    fn alloc_scanout(
        &mut self,
        output: OutputId,
        format: PixelFormat,
    ) -> Result<Scanout, DeviceError> {
        let out = *self
            .outputs
            .iter()
            .find(|o| o.id == output)
            .ok_or(DeviceError::InvalidArgument)?;
        if !out.formats.contains(format) {
            return Err(DeviceError::Unsupported);
        }
        let bpp = format.bytes_per_pixel();
        let stride = out.mode.width * bpp;
        let len = (stride * out.mode.height) as usize;
        let id = ScanoutId(self.next_scanout_id);
        self.next_scanout_id += 1;
        let info = Scanout {
            id,
            output,
            epoch: self.epoch,
            width: out.mode.width,
            height: out.mode.height,
            stride,
            format,
        };
        self.scanouts.insert(
            id,
            ScanoutBuf {
                info,
                pixels: vec![0; len],
            },
        );
        Ok(info)
    }

    fn write_scanout(
        &mut self,
        scanout: ScanoutId,
        rect: ScanoutRect,
        src: &[u8],
        src_stride: u32,
    ) -> Result<(), DeviceError> {
        let slot = self
            .scanouts
            .get_mut(&scanout)
            .ok_or(DeviceError::StaleHandle)?;
        let bpp = slot.info.format.bytes_per_pixel() as usize;
        let row_bytes = rect.width as usize * bpp;
        for row in 0..rect.height as usize {
            let src_start = row * src_stride as usize;
            let dst_start =
                (rect.y as usize + row) * slot.info.stride as usize + rect.x as usize * bpp;
            slot.pixels[dst_start..dst_start + row_bytes]
                .copy_from_slice(&src[src_start..src_start + row_bytes]);
        }
        Ok(())
    }

    fn commit(
        &mut self,
        output: OutputId,
        scanout: ScanoutId,
        damage: &[ScanoutRect],
    ) -> Result<CommitId, DeviceError> {
        if damage.len() > MAX_COMMIT_RECTS {
            return Err(DeviceError::InvalidArgument);
        }
        let cid = CommitId(self.next_commit_id);
        self.next_commit_id += 1;
        let prev = self.committed.insert(output, scanout);
        self.events
            .push_back(DisplayEvent::completed(cid, self.clock_now));
        if let Some(prev_id) = prev
            && prev_id != scanout
        {
            self.events.push_back(DisplayEvent::released(prev_id));
        }
        Ok(cid)
    }

    fn set_power(&mut self, _output: OutputId, _power: PanelPower) -> Result<(), DeviceError> {
        Ok(())
    }

    fn take_events(&mut self, out: &mut Vec<DisplayEvent>) -> usize {
        let count = self.events.len();
        out.extend(self.events.drain(..));
        count
    }
}

/// In-process [`InputDevice`] with server-reserved stop, check, and switch keys.
pub struct MockInput {
    info: InputDeviceInfo,
    records: VecDeque<InputRecord>,
}

impl MockInput {
    pub fn default_keyboard() -> Self {
        Self {
            info: InputDeviceInfo {
                epoch: DeviceEpoch::new(1).expect("epoch 1"),
                kind: InputKind::Keyboard,
                layout: LayoutHint(1),
                reserved_keys: vec![
                    ReservedKeyEntry {
                        usage: DEFAULT_STOP_KEY,
                        kind: ReservedKind::Stop,
                    },
                    ReservedKeyEntry {
                        usage: DEFAULT_CHECK_KEY,
                        kind: ReservedKind::System,
                    },
                    ReservedKeyEntry {
                        usage: DEFAULT_SWITCH_KEY,
                        kind: ReservedKind::System,
                    },
                ],
            },
            records: VecDeque::new(),
        }
    }

    pub fn inject(&mut self, record: InputRecord) {
        self.records.push_back(record);
    }
}

impl InputDevice for MockInput {
    fn info(&self) -> InputDeviceInfo {
        self.info.clone()
    }

    fn take_records(&mut self, out: &mut Vec<InputRecord>) -> usize {
        let count = self.records.len();
        out.extend(self.records.drain(..));
        count
    }

    fn query_state(&self, _out: &mut Vec<HidUsage>) -> Result<(), DeviceError> {
        Ok(())
    }

    fn take_events(&mut self, _out: &mut Vec<InputEvent>) -> usize {
        0
    }
}

#[derive(Clone, Debug)]
pub struct MockMemory(pub Vec<u8>);

#[derive(Default)]
struct MockConn {
    calls: VecDeque<(Vec<u8>, Option<MockMemory>)>,
    queued: VecDeque<Vec<u8>>,
    replies: VecDeque<Vec<u8>>,
    events: VecDeque<Vec<u8>>,
    events_taken: u64,
    closed: bool,
    post_blocked: bool,
}

/// In-process [`SessionTransport`] for server integration and golden tests.
#[derive(Default)]
pub struct MockTransport {
    accepts: VecDeque<Accepted>,
    ended: VecDeque<ConnId>,
    conns: BTreeMap<ConnId, MockConn>,
    next_conn: u64,
}

impl MockTransport {
    pub fn connect(&mut self, peer: PeerId) -> ConnId {
        self.next_conn += 1;
        let conn = ConnId(self.next_conn);
        self.conns.insert(conn, MockConn::default());
        self.accepts.push_back(Accepted { conn, peer });
        conn
    }

    pub fn disconnect(&mut self, conn: ConnId) {
        if let Some(c) = self.conns.get_mut(&conn) {
            c.closed = true;
        }
        self.ended.push_back(conn);
    }

    pub fn set_post_blocked(&mut self, conn: ConnId, blocked: bool) {
        if let Some(c) = self.conns.get_mut(&conn) {
            c.post_blocked = blocked;
        }
    }

    pub fn send_call(&mut self, conn: ConnId, frame: Vec<u8>, mem: Option<Vec<u8>>) {
        let c = self.conns.get_mut(&conn).expect("conn exists");
        c.calls.push_back((frame, mem.map(MockMemory)));
    }

    pub fn send_queued(&mut self, conn: ConnId, frame: Vec<u8>) {
        let c = self.conns.get_mut(&conn).expect("conn exists");
        c.queued.push_back(frame);
    }

    pub fn take_reply(&mut self, conn: ConnId) -> Option<Vec<u8>> {
        self.conns.get_mut(&conn)?.replies.pop_front()
    }

    pub fn take_event(&mut self, conn: ConnId) -> Option<Vec<u8>> {
        let c = self.conns.get_mut(&conn)?;
        let ev = c.events.pop_front()?;
        c.events_taken += 1;
        Some(ev)
    }

    pub fn drain_replies_and_events(&mut self, conn: ConnId) -> (Vec<Vec<u8>>, Vec<Vec<u8>>) {
        let mut replies = Vec::new();
        while let Some(r) = self.take_reply(conn) {
            replies.push(r);
        }
        let mut events = Vec::new();
        while let Some(e) = self.take_event(conn) {
            events.push(e);
        }
        (replies, events)
    }
}

impl SessionTransport for MockTransport {
    type Memory = MockMemory;

    fn accept(&mut self) -> Option<Accepted> {
        self.accepts.pop_front()
    }

    fn take_call(&mut self, conn: ConnId, buf: &mut [u8]) -> Option<Call<Self::Memory>> {
        let c = self.conns.get_mut(&conn)?;
        let (frame, mem) = c.calls.pop_front()?;
        let len = frame.len().min(buf.len());
        buf[..len].copy_from_slice(&frame[..len]);
        Some(Call { len, memory: mem })
    }

    fn take_queued(&mut self, conn: ConnId, buf: &mut [u8]) -> Option<usize> {
        let c = self.conns.get_mut(&conn)?;
        let frame = c.queued.pop_front()?;
        let len = frame.len().min(buf.len());
        buf[..len].copy_from_slice(&frame[..len]);
        Some(len)
    }

    fn reply(&mut self, conn: ConnId, bytes: &[u8]) -> Result<(), TransportError> {
        let c = self
            .conns
            .get_mut(&conn)
            .ok_or(TransportError::UnknownConn)?;
        if c.closed {
            return Err(TransportError::Closed);
        }
        c.replies.push_back(bytes.to_vec());
        Ok(())
    }

    fn post(&mut self, conn: ConnId, bytes: &[u8]) -> Result<(), TransportError> {
        let c = self
            .conns
            .get_mut(&conn)
            .ok_or(TransportError::UnknownConn)?;
        if c.closed {
            return Err(TransportError::Closed);
        }
        if c.post_blocked {
            return Err(TransportError::QueueFull);
        }
        c.events.push_back(bytes.to_vec());
        Ok(())
    }

    fn copy_rows(
        &self,
        mem: &Self::Memory,
        src: CopySource,
        dst: &mut [u8],
        dst_stride: u32,
    ) -> Result<(), CopyFault> {
        let row_bytes = src.width as usize * src.bytes_per_pixel as usize;
        for row in 0..src.height as usize {
            let src_start = src.offset as usize
                + (src.y as usize + row) * src.stride as usize
                + src.x as usize * src.bytes_per_pixel as usize;
            let dst_start = row * dst_stride as usize;
            let src_slice = mem
                .0
                .get(src_start..src_start + row_bytes)
                .ok_or(CopyFault::OutOfBounds)?;
            let dst_slice = dst
                .get_mut(dst_start..dst_start + row_bytes)
                .ok_or(CopyFault::OutOfBounds)?;
            dst_slice.copy_from_slice(src_slice);
        }
        Ok(())
    }

    fn drop_memory(&mut self, _mem: Self::Memory) {}

    fn close(&mut self, conn: ConnId) {
        if let Some(c) = self.conns.get_mut(&conn) {
            c.closed = true;
        }
    }

    fn ended(&mut self) -> Option<ConnId> {
        self.ended.pop_front()
    }

    fn events_taken(&self, conn: ConnId) -> u64 {
        self.conns.get(&conn).map_or(0, |c| c.events_taken)
    }
}

/// In-process Priority-0 [`StopPort`] recording all stop requests.
#[derive(Default)]
pub struct MockStopPort {
    pub requests: Vec<StopRequest>,
    reports: VecDeque<StopReport>,
    next_id: u64,
}

impl StopPort for MockStopPort {
    fn request(&mut self, req: StopRequest) -> Result<StopId, StopError> {
        self.next_id += 1;
        let id = StopId(self.next_id);
        self.requests.push(req);
        self.reports.push_back(StopReport {
            id,
            progress: StopProgress::Accepted,
        });
        Ok(id)
    }

    fn take_reports(&mut self, out: &mut Vec<StopReport>) -> usize {
        let count = self.reports.len();
        out.extend(self.reports.drain(..));
        count
    }
}

/// Complete in-process [`ServerHost`] for `ServerLoop` tests.
pub struct MockHost {
    pub now: MonoTime,
    pub displays: Vec<MockDisplay>,
    pub inputs: Vec<MockInput>,
    pub transport: MockTransport,
    pub stop_port: MockStopPort,
}

impl MockHost {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            now: MonoTime::from_nanos(1_000_000),
            displays: vec![MockDisplay::new(width, height)],
            inputs: vec![MockInput::default_keyboard()],
            transport: MockTransport::default(),
            stop_port: MockStopPort::default(),
        }
    }

    pub fn set_now(&mut self, now: MonoTime) {
        self.now = now;
        for d in &mut self.displays {
            d.clock_now = now;
        }
    }

    pub fn inject_key(&mut self, usage: HidUsage, state: KeyState, time: MonoTime) {
        self.inputs[0].inject(InputRecord {
            time,
            body: RecordBody::Key { usage, state },
        });
        self.inputs[0].inject(InputRecord {
            time,
            body: RecordBody::PacketEnd,
        });
    }

    pub fn committed_pixels(&self) -> (BufferDesc, Vec<u8>) {
        self.displays[0]
            .committed_buffer(OutputId(0))
            .expect("committed scanout buffer")
    }
}

impl ServerHost for MockHost {
    type Display = MockDisplay;
    type Input = MockInput;
    type Transport = MockTransport;
    type Stop = MockStopPort;

    fn now(&self) -> MonoTime {
        self.now
    }

    fn wait(&mut self, _deadline: Option<MonoTime>) -> ServerWaitEnd {
        ServerWaitEnd::Ready
    }

    fn displays(&self) -> &[Self::Display] {
        &self.displays
    }

    fn displays_mut(&mut self) -> &mut [Self::Display] {
        &mut self.displays
    }

    fn inputs(&self) -> &[Self::Input] {
        &self.inputs
    }

    fn inputs_mut(&mut self) -> &mut [Self::Input] {
        &mut self.inputs
    }

    fn transport(&self) -> &Self::Transport {
        &self.transport
    }

    fn transport_mut(&mut self) -> &mut Self::Transport {
        &mut self.transport
    }

    fn stop_port(&self) -> &Self::Stop {
        &self.stop_port
    }

    fn stop_port_mut(&mut self) -> &mut Self::Stop {
        &mut self.stop_port
    }

    fn parts_mut(
        &mut self,
    ) -> HostPartsMut<'_, Self::Display, Self::Input, Self::Transport, Self::Stop> {
        HostPartsMut {
            displays: &mut self.displays,
            inputs: &mut self.inputs,
            transport: &mut self.transport,
            stop_port: &mut self.stop_port,
        }
    }
}

pub fn make_server(
    width: u32,
    height: u32,
    trusted_bar_height: u32,
    peers: &[(PeerId, SessionRole)],
) -> (ServerLoop<FullscreenPolicy, MockMemory>, MockHost) {
    let mut cfg = ServerLoopConfig::default().with_trusted_bar_height(trusted_bar_height);
    cfg.base_config.output_width = width;
    cfg.base_config.output_height = height;
    let mut pt = PolicyTable::new(cfg.base_config.quotas);
    for &(peer, role) in peers {
        pt.insert(peer, role, None);
    }
    let mut host = MockHost::new(width, height);
    let policy =
        FullscreenPolicy::new(width, height).with_trusted_reserved_height(trusted_bar_height);
    let server = ServerLoop::new(cfg, pt, policy, &mut host).expect("ServerLoop::new");
    (server, host)
}

pub fn make_server_v2(
    width: u32,
    height: u32,
    trusted_bar_height: u32,
    peers: &[(PeerId, SessionRole)],
) -> (ServerLoop<FullscreenPolicy, MockMemory>, MockHost) {
    let mut cfg = ServerLoopConfig::default().with_trusted_bar_height(trusted_bar_height);
    cfg.base_config = ServerConfig::v0_v2(Epoch::new(1));
    cfg.base_config.output_width = width;
    cfg.base_config.output_height = height;
    let mut pt = PolicyTable::new(cfg.base_config.quotas);
    for &(peer, role) in peers {
        pt.insert(peer, role, None);
    }
    let mut host = MockHost::new(width, height);
    let policy =
        FullscreenPolicy::new(width, height).with_trusted_reserved_height(trusted_bar_height);
    let server = ServerLoop::new(cfg, pt, policy, &mut host).expect("ServerLoop::new v2");
    (server, host)
}

pub fn connect_app<P: WindowPolicy>(
    server: &mut ServerLoop<P, MockMemory>,
    host: &mut MockHost,
    peer: PeerId,
    buf_w: u32,
    buf_h: u32,
    pixels: Vec<u8>,
) -> ConnId {
    let conn = host.transport.connect(peer);
    host.transport.send_call(
        conn,
        encode_req(
            ObjectId::SESSION,
            Request::Hello {
                queued_before: 0,
                major: PROTOCOL_MAJOR,
                session_version: 1,
            },
        ),
        None,
    );
    host.transport.send_call(
        conn,
        encode_req(
            ObjectId::SESSION,
            Request::Bind {
                queued_before: 0,
                interface: InterfaceId::Seat.number(),
                new_id: oid(2),
                version: 1,
            },
        ),
        None,
    );
    host.transport.send_call(
        conn,
        encode_req(
            oid(2),
            Request::SeatGetKeyboard {
                queued_before: 0,
                new_id: oid(3),
                version: 1,
            },
        ),
        None,
    );
    host.transport.send_call(
        conn,
        encode_req(
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 0,
                new_id: oid(4),
                version: 1,
            },
        ),
        None,
    );
    host.transport.send_call(
        conn,
        encode_req(
            ObjectId::SESSION,
            Request::CreateAppView {
                queued_before: 0,
                new_id: oid(5),
                version: 1,
                surface: oid(4),
            },
        ),
        None,
    );
    host.transport.send_call(
        conn,
        encode_req(
            ObjectId::SESSION,
            Request::CreateBuffer {
                queued_before: 0,
                new_id: oid(6),
                version: 1,
                width: buf_w,
                height: buf_h,
                stride: buf_w * 4,
                format: PixelFormat::Rgba8Premul,
            },
        ),
        Some(pixels),
    );
    server.run_until_idle(host, 256);
    let mut damage = DamageRectList::new();
    let _ = damage.push(RawDamageRect {
        x: 0,
        y: 0,
        width: buf_w,
        height: buf_h,
    });
    host.transport.send_queued(
        conn,
        encode_req(
            oid(4),
            Request::SurfaceCommit {
                seq: 1,
                buffer: oid(6),
                damage,
            },
        ),
    );
    server.run_until_idle(host, 256);
    let (replies, _) = host.transport.drain_replies_and_events(conn);
    assert_eq!(replies.len(), 6, "expected 6 call replies for app setup");
    for r in replies.iter().skip(1) {
        let ev = decode_evt(r, InterfaceId::Session);
        assert!(
            matches!(
                ev,
                Event::Reply {
                    status: ReplyStatus::Ok,
                    ..
                }
            ),
            "unexpected reply: {ev:?}"
        );
    }
    conn
}

pub fn connect_shell<P: WindowPolicy>(
    server: &mut ServerLoop<P, MockMemory>,
    host: &mut MockHost,
    peer: PeerId,
    buf_w: u32,
    buf_h: u32,
    pixels: Vec<u8>,
) -> ConnId {
    let conn = host.transport.connect(peer);
    host.transport.send_call(
        conn,
        encode_req(
            ObjectId::SESSION,
            Request::Hello {
                queued_before: 0,
                major: PROTOCOL_MAJOR,
                session_version: 1,
            },
        ),
        None,
    );
    host.transport.send_call(
        conn,
        encode_req(
            ObjectId::SESSION,
            Request::Bind {
                queued_before: 0,
                interface: InterfaceId::ShellManager.number(),
                new_id: oid(2),
                version: 1,
            },
        ),
        None,
    );
    host.transport.send_call(
        conn,
        encode_req(
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 0,
                new_id: oid(3),
                version: 1,
            },
        ),
        None,
    );
    host.transport.send_call(
        conn,
        encode_req(
            oid(2),
            Request::Shell(ShellRequest::CreateShellSurface {
                queued_before: 0,
                new_id: oid(4),
                version: 1,
                surface: oid(3),
                role: ShellSurfaceRole::StatusBar,
            }),
        ),
        None,
    );
    host.transport.send_call(
        conn,
        encode_req(
            ObjectId::SESSION,
            Request::CreateBuffer {
                queued_before: 0,
                new_id: oid(5),
                version: 1,
                width: buf_w,
                height: buf_h,
                stride: buf_w * 4,
                format: PixelFormat::Rgba8Premul,
            },
        ),
        Some(pixels),
    );
    server.run_until_idle(host, 256);
    let mut damage = DamageRectList::new();
    let _ = damage.push(RawDamageRect {
        x: 0,
        y: 0,
        width: buf_w,
        height: buf_h,
    });
    host.transport.send_queued(
        conn,
        encode_req(
            oid(3),
            Request::SurfaceCommit {
                seq: 1,
                buffer: oid(5),
                damage,
            },
        ),
    );
    server.run_until_idle(host, 256);
    let (replies, _) = host.transport.drain_replies_and_events(conn);
    assert_eq!(replies.len(), 5, "expected 5 call replies for shell setup");
    for r in replies.iter().skip(1) {
        let ev = decode_evt(r, InterfaceId::Session);
        assert!(
            matches!(
                ev,
                Event::Reply {
                    status: ReplyStatus::Ok,
                    ..
                }
            ),
            "unexpected shell reply: {ev:?}"
        );
    }
    conn
}
