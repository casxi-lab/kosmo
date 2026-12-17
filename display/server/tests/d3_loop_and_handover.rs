//! D3 server event loop fairness, preemption, sliced copy/compositing,
//! `CopyFault` handling, subset degraded profiles (`SB07`–`SB11`), and display
//! ownership handover (`HO01`).

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use kosmo_compositor::SLICE_PX;
use kosmo_focus::{ReservedKey, ReservedKind};
use kosmo_proto::{
    DamageRectList, Direction, Event, InterfaceId, MAX_FRAME, Message, ObjectId, PROTOCOL_MAJOR,
    RawDamageRect, ReplyStatus, Request, SessionRole, ViolationReason, decode_with_interface,
    encode_message,
};
use kosmo_server::{
    Accepted, Call, CommitId, ConnId, CopyFault, CopySource, DEFAULT_STOP_KEY, DeviceEpoch,
    DeviceError, DisplayCapabilities, DisplayDevice, DisplayEvent, DisplayInfo, DisplayMode,
    HostPartsMut, InputDevice, InputDeviceInfo, InputEvent, InputKind, LayoutHint, OutputId,
    OutputInfo, PanelPower, PeerId, PixelFormatSet, PolicyDecision, PolicyEvent, PolicyLayer,
    PolicyOutputId, PolicyRect, PolicyTable, REQ_PER_ROUND, ReservedKeyEntry, Scanout, ScanoutId,
    ScanoutRect, ServerHost, ServerLoop, ServerLoopConfig, ServerWaitEnd, SessionTransport,
    StopError, StopId, StopPort, StopReport, StopRequest, TransformSet, TransportError,
    WindowPolicy,
};
use kosmo_types::{
    BufferDesc, DamageRect, HidUsage, InputRecord, KeyState, MonoTime, PixelFormat, RecordBody,
    convert,
};

#[allow(clippy::unwrap_used, reason = "test helper encoding valid Request")]
fn encode_req(object: ObjectId, req: Request) -> Vec<u8> {
    let mut buf = [0u8; MAX_FRAME];
    let len = encode_message(object, &Message::Request(req), &mut buf).unwrap();
    buf[..len].to_vec()
}

#[allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "test helper decoding Event"
)]
fn decode_evt(bytes: &[u8], iface: InterfaceId) -> Event {
    let (_, msg) = decode_with_interface(bytes, iface, 1, Direction::Event).unwrap();
    match msg {
        Message::Event(evt) => evt,
        other => panic!("expected Event, got {other:?}"),
    }
}

#[allow(
    clippy::unwrap_used,
    reason = "test helper constructing non-zero ObjectId"
)]
fn oid(raw: u32) -> ObjectId {
    ObjectId::new(raw).unwrap()
}

#[derive(Clone)]
struct MockScanoutBuf {
    info: Scanout,
    pixels: Vec<u8>,
}

struct MockDisplay {
    epoch: DeviceEpoch,
    capabilities: DisplayCapabilities,
    outputs: Vec<OutputInfo>,
    held: bool,
    scanouts: BTreeMap<ScanoutId, MockScanoutBuf>,
    in_flight: BTreeMap<OutputId, (CommitId, ScanoutId)>,
    scanning_out: BTreeMap<OutputId, ScanoutId>,
    events: VecDeque<DisplayEvent>,
    commits: Vec<(OutputId, ScanoutId, Vec<ScanoutRect>, CommitId)>,
    write_calls: usize,
    commit_calls: usize,
    power_calls: usize,
    fail_next_commit_not_holder: bool,
    fail_alloc_scanout: bool,
    next_scanout_id: u64,
    next_commit_id: u64,
}

impl MockDisplay {
    #[allow(clippy::unwrap_used, reason = "1 is a valid non-zero DeviceEpoch")]
    fn new(width: u32, height: u32, caps: DisplayCapabilities, formats: PixelFormatSet) -> Self {
        Self {
            epoch: DeviceEpoch::new(1).unwrap(),
            capabilities: caps,
            outputs: vec![OutputInfo {
                id: OutputId(0),
                mode: DisplayMode {
                    width,
                    height,
                    refresh_mhz: 60_000,
                },
                formats,
                transforms: TransformSet::IDENTITY,
            }],
            held: true,
            scanouts: BTreeMap::new(),
            in_flight: BTreeMap::new(),
            scanning_out: BTreeMap::new(),
            events: VecDeque::new(),
            commits: Vec::new(),
            write_calls: 0,
            commit_calls: 0,
            power_calls: 0,
            fail_next_commit_not_holder: false,
            fail_alloc_scanout: false,
            next_scanout_id: 1,
            next_commit_id: 1,
        }
    }

    fn complete_commit(&mut self, output: OutputId, time_ns: u64) {
        if let Some((cid, scan_id)) = self.in_flight.remove(&output) {
            self.events
                .push_back(DisplayEvent::completed(cid, MonoTime::from_nanos(time_ns)));
            let prev = self.scanning_out.insert(output, scan_id);
            if self.capabilities.released
                && let Some(prev_scan) = prev
                && prev_scan != scan_id
            {
                self.events.push_back(DisplayEvent::released(prev_scan));
            }
        }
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
        if !self.held || self.fail_alloc_scanout {
            return Err(DeviceError::NotHolder);
        }
        let out = *self
            .outputs
            .iter()
            .find(|o| o.id == output)
            .ok_or(DeviceError::InvalidArgument)?;
        if !out.formats.contains(format) {
            return Err(DeviceError::Unsupported);
        }
        let live = self
            .scanouts
            .values()
            .filter(|s| s.info.output == output && s.info.epoch == self.epoch)
            .count();
        if live >= self.capabilities.max_scanouts as usize {
            return Err(DeviceError::Exhausted);
        }
        let stride = out.mode.width * format.bytes_per_pixel();
        let bytes = (stride * out.mode.height) as usize;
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
            MockScanoutBuf {
                info,
                pixels: vec![0; bytes],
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
        self.write_calls += 1;
        if !self.held || self.fail_alloc_scanout {
            return Err(DeviceError::NotHolder);
        }
        let entry = self
            .scanouts
            .get_mut(&scanout)
            .ok_or(DeviceError::StaleHandle)?;
        if entry.info.epoch != self.epoch {
            return Err(DeviceError::StaleHandle);
        }
        let bpp = entry.info.format.bytes_per_pixel();
        let row_bytes = rect.width * bpp;
        for r in 0..rect.height {
            let s_off = (r * src_stride) as usize;
            let d_off = ((rect.y + r) * entry.info.stride + rect.x * bpp) as usize;
            entry.pixels[d_off..d_off + row_bytes as usize]
                .copy_from_slice(&src[s_off..s_off + row_bytes as usize]);
        }
        Ok(())
    }

    fn commit(
        &mut self,
        output: OutputId,
        scanout: ScanoutId,
        damage: &[ScanoutRect],
    ) -> Result<CommitId, DeviceError> {
        self.commit_calls += 1;
        if !self.held || self.fail_next_commit_not_holder {
            self.fail_next_commit_not_holder = false;
            return Err(DeviceError::NotHolder);
        }
        let entry = self
            .scanouts
            .get(&scanout)
            .ok_or(DeviceError::StaleHandle)?;
        if entry.info.epoch != self.epoch {
            return Err(DeviceError::StaleHandle);
        }
        if self.in_flight.contains_key(&output) {
            return Err(DeviceError::Busy);
        }
        let id = CommitId(self.next_commit_id);
        self.next_commit_id += 1;
        self.in_flight.insert(output, (id, scanout));
        self.commits.push((output, scanout, damage.to_vec(), id));
        Ok(id)
    }

    fn set_power(&mut self, _output: OutputId, _power: PanelPower) -> Result<(), DeviceError> {
        self.power_calls += 1;
        if !self.capabilities.panel_power {
            return Err(DeviceError::Unsupported);
        }
        Ok(())
    }

    fn take_events(&mut self, out: &mut Vec<DisplayEvent>) -> usize {
        let mut n = 0;
        while let Some(ev) = self.events.pop_front() {
            out.push(ev);
            n += 1;
        }
        n
    }
}

struct MockInput {
    info: InputDeviceInfo,
    records: VecDeque<InputRecord>,
}

impl MockInput {
    #[allow(clippy::unwrap_used, reason = "1 is a valid non-zero DeviceEpoch")]
    fn new(reserved_keys: Vec<ReservedKeyEntry>) -> Self {
        Self {
            info: InputDeviceInfo {
                epoch: DeviceEpoch::new(1).unwrap(),
                kind: InputKind::Keyboard,
                layout: LayoutHint(0),
                reserved_keys,
            },
            records: VecDeque::new(),
        }
    }
}

impl InputDevice for MockInput {
    fn info(&self) -> InputDeviceInfo {
        self.info.clone()
    }

    fn take_records(&mut self, out: &mut Vec<InputRecord>) -> usize {
        let mut n = 0;
        while let Some(r) = self.records.pop_front() {
            out.push(r);
            n += 1;
        }
        n
    }

    fn query_state(&self, _out: &mut Vec<HidUsage>) -> Result<(), DeviceError> {
        Ok(())
    }

    fn take_events(&mut self, _out: &mut Vec<InputEvent>) -> usize {
        0
    }
}

#[derive(Clone)]
struct MemObj {
    id: u64,
    bytes: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum TransportIoOp {
    Post(ConnId, Vec<u8>),
    Reply(ConnId, Vec<u8>),
}

#[derive(Default)]
struct ConnQueue {
    calls: VecDeque<(Vec<u8>, Option<MemObj>)>,
    queued: VecDeque<Vec<u8>>,
    replies: VecDeque<Vec<u8>>,
    events: VecDeque<Vec<u8>>,
    events_taken: u64,
    wire_events_taken: u64,
    closed: bool,
}

#[derive(Default)]
struct MockTransport {
    accepts: VecDeque<Accepted>,
    ended: VecDeque<ConnId>,
    conns: BTreeMap<ConnId, ConnQueue>,
    faulted_mems: BTreeSet<u64>,
    next_conn: u64,
    next_mem: u64,
    dropped_mems: usize,
    wire_header_cursor_mode: bool,
    dispatch_order: Vec<ConnId>,
    io_ops: Vec<TransportIoOp>,
}

impl MockTransport {
    fn connect(&mut self, peer: PeerId) -> ConnId {
        self.next_conn += 1;
        let conn = ConnId(self.next_conn);
        self.conns.insert(conn, ConnQueue::default());
        self.accepts.push_back(Accepted { conn, peer });
        conn
    }

    #[allow(
        clippy::unwrap_used,
        reason = "test helper pushing call onto known conn"
    )]
    fn push_call(
        &mut self,
        conn: ConnId,
        frame: Vec<u8>,
        mem_bytes: Option<Vec<u8>>,
    ) -> Option<u64> {
        let mem = mem_bytes.map(|bytes| {
            self.next_mem += 1;
            MemObj {
                id: self.next_mem,
                bytes,
            }
        });
        let id = mem.as_ref().map(|m| m.id);
        self.conns
            .get_mut(&conn)
            .unwrap()
            .calls
            .push_back((frame, mem));
        id
    }

    #[allow(
        clippy::unwrap_used,
        reason = "test helper pushing queued onto known conn"
    )]
    fn push_queued(&mut self, conn: ConnId, frame: Vec<u8>) {
        self.conns.get_mut(&conn).unwrap().queued.push_back(frame);
    }

    fn pop_event(&mut self, conn: ConnId) -> Option<Vec<u8>> {
        let c = self.conns.get_mut(&conn)?;
        let ev = c.events.pop_front()?;
        c.events_taken += 1;
        Some(ev)
    }

    fn pop_reply(&mut self, conn: ConnId) -> Option<Vec<u8>> {
        self.conns.get_mut(&conn)?.replies.pop_front()
    }
}

impl SessionTransport for MockTransport {
    type Memory = MemObj;

    fn accept(&mut self) -> Option<Accepted> {
        self.accepts.pop_front()
    }

    fn take_call(&mut self, conn: ConnId, out: &mut [u8]) -> Option<Call<Self::Memory>> {
        let c = self.conns.get_mut(&conn)?;
        let (frame, mem) = c.calls.pop_front()?;
        if self.wire_header_cursor_mode {
            c.wire_events_taken = c.events_taken;
        }
        self.dispatch_order.push(conn);
        out[..frame.len()].copy_from_slice(&frame);
        Some(Call {
            len: frame.len(),
            memory: mem,
        })
    }

    fn take_queued(&mut self, conn: ConnId, out: &mut [u8]) -> Option<usize> {
        let c = self.conns.get_mut(&conn)?;
        let frame = c.queued.pop_front()?;
        if self.wire_header_cursor_mode {
            c.wire_events_taken = c.events_taken;
        }
        self.dispatch_order.push(conn);
        out[..frame.len()].copy_from_slice(&frame);
        Some(frame.len())
    }

    fn reply(&mut self, conn: ConnId, frame: &[u8]) -> Result<(), TransportError> {
        let c = self
            .conns
            .get_mut(&conn)
            .ok_or(TransportError::UnknownConn)?;
        c.replies.push_back(frame.to_vec());
        self.io_ops.push(TransportIoOp::Reply(conn, frame.to_vec()));
        Ok(())
    }

    fn post(&mut self, conn: ConnId, frame: &[u8]) -> Result<(), TransportError> {
        let c = self
            .conns
            .get_mut(&conn)
            .ok_or(TransportError::UnknownConn)?;
        if c.closed {
            return Err(TransportError::Closed);
        }
        c.events.push_back(frame.to_vec());
        self.io_ops.push(TransportIoOp::Post(conn, frame.to_vec()));
        Ok(())
    }

    fn events_taken(&self, conn: ConnId) -> u64 {
        self.conns.get(&conn).map_or(0, |c| {
            if self.wire_header_cursor_mode {
                c.wire_events_taken
            } else {
                c.events_taken
            }
        })
    }

    fn close(&mut self, conn: ConnId) {
        if let Some(c) = self.conns.get_mut(&conn) {
            c.closed = true;
        }
    }

    fn ended(&mut self) -> Option<ConnId> {
        self.ended.pop_front()
    }

    fn copy_rows(
        &self,
        mem: &Self::Memory,
        src: CopySource,
        dst: &mut [u8],
        dst_stride: u32,
    ) -> Result<(), CopyFault> {
        if self.faulted_mems.contains(&mem.id) {
            return Err(CopyFault::MappingFault);
        }
        let row_bytes = (src.width * src.bytes_per_pixel) as usize;
        let x_bytes = (src.x * src.bytes_per_pixel) as usize;
        for r in 0..src.height {
            let s_off = src.offset as usize + (src.y + r) as usize * src.stride as usize + x_bytes;
            let d_off = r as usize * dst_stride as usize;
            let s = mem
                .bytes
                .get(s_off..s_off + row_bytes)
                .ok_or(CopyFault::OutOfBounds)?;
            let d = dst
                .get_mut(d_off..d_off + row_bytes)
                .ok_or(CopyFault::OutOfBounds)?;
            d.copy_from_slice(s);
        }
        Ok(())
    }

    fn drop_memory(&mut self, _mem: Self::Memory) {
        self.dropped_mems += 1;
    }
}

#[derive(Default)]
struct MockStopPort {
    requests: Vec<StopRequest>,
    next_id: u64,
    return_full: bool,
}

impl StopPort for MockStopPort {
    fn request(&mut self, req: StopRequest) -> Result<StopId, StopError> {
        if self.return_full {
            return Err(StopError::Full);
        }
        self.next_id += 1;
        self.requests.push(req);
        Ok(StopId(self.next_id))
    }

    fn take_reports(&mut self, _out: &mut Vec<StopReport>) -> usize {
        0
    }
}

struct MockHost {
    now: MonoTime,
    displays: Vec<MockDisplay>,
    inputs: Vec<MockInput>,
    transport: MockTransport,
    stop_port: MockStopPort,
}

impl MockHost {
    fn new(width: u32, height: u32, caps: DisplayCapabilities, formats: PixelFormatSet) -> Self {
        Self {
            now: MonoTime::ZERO,
            displays: vec![MockDisplay::new(width, height, caps, formats)],
            inputs: vec![MockInput::new(vec![ReservedKeyEntry {
                usage: DEFAULT_STOP_KEY,
                kind: ReservedKind::Stop,
            }])],
            transport: MockTransport::default(),
            stop_port: MockStopPort::default(),
        }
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
        ServerWaitEnd::Idle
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

struct FullscreenPolicy {
    width: u32,
    height: u32,
}

impl WindowPolicy for FullscreenPolicy {
    fn handle(&mut self, event: PolicyEvent, out: &mut Vec<PolicyDecision>) {
        if let PolicyEvent::ViewCreated { session, view, .. } = event {
            out.push(PolicyDecision::Place {
                view,
                output: PolicyOutputId(0),
                layer: PolicyLayer::Application,
                rect: PolicyRect::new(0, 0, self.width, self.height),
            });
            out.push(PolicyDecision::SetFocus { view: Some(view) });
            out.push(PolicyDecision::SetForeground {
                session: Some(session),
            });
        }
    }
}

#[allow(
    clippy::unwrap_used,
    reason = "test setup helper creates valid session+buffer"
)]
fn setup_session_with_view(
    host: &mut MockHost,
    loop_srv: &mut ServerLoop<FullscreenPolicy, MemObj>,
    peer: PeerId,
    width: u32,
    height: u32,
    format: PixelFormat,
    pixels: Vec<u8>,
) -> (ConnId, u64) {
    let conn = host.transport.connect(peer);
    let stride = width * format.bytes_per_pixel();
    host.transport.push_call(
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
    host.transport.push_call(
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
    host.transport.push_call(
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
    host.transport.push_call(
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
    host.transport.push_call(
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
    let mem_id = host
        .transport
        .push_call(
            conn,
            encode_req(
                ObjectId::SESSION,
                Request::CreateBuffer {
                    queued_before: 0,
                    new_id: oid(6),
                    version: 1,
                    width,
                    height,
                    stride,
                    format,
                },
            ),
            Some(pixels),
        )
        .unwrap();
    loop_srv.run_until_idle(host, 16);
    while host.transport.pop_reply(conn).is_some() {}
    while host.transport.pop_event(conn).is_some() {}
    (conn, mem_id)
}

#[test]
fn fairness_req_per_round_8_and_priority_preemption() {
    let caps = DisplayCapabilities {
        vblank: true,
        released: true,
        max_scanouts: 2,
        panel_power: false,
    };
    let mut host = MockHost::new(
        64,
        48,
        caps,
        PixelFormatSet::from_format(PixelFormat::Rgba8Premul),
    );
    let cfg = ServerLoopConfig {
        reserved_keys: vec![ReservedKey {
            usage: DEFAULT_STOP_KEY,
            kind: ReservedKind::Stop,
        }],
        ..Default::default()
    };
    let pt = PolicyTable::new(cfg.base_config.quotas)
        .with_peer(PeerId(1), SessionRole::APPLICATION, None)
        .with_peer(PeerId(2), SessionRole::APPLICATION, None);
    let mut loop_srv = ServerLoop::new(
        cfg,
        pt,
        FullscreenPolicy {
            width: 64,
            height: 48,
        },
        &mut host,
    )
    .unwrap();

    // Connect A and B and establish both
    let (conn_a, _) = setup_session_with_view(
        &mut host,
        &mut loop_srv,
        PeerId(1),
        64,
        48,
        PixelFormat::Rgba8Premul,
        vec![0; 64 * 48 * 4],
    );
    let (conn_b, _) = setup_session_with_view(
        &mut host,
        &mut loop_srv,
        PeerId(2),
        64,
        48,
        PixelFormat::Rgba8Premul,
        vec![0; 64 * 48 * 4],
    );

    // Flood A with 20 CreateSurface calls (A fails at quota after a bit or succeeds; use Ping/Sync? Wait: queued BufferDestroy/Commit or CreateSurface calls)
    // Actually use `CreateSurface` calls with incrementing IDs, or `SurfaceCommit` with seq 1..=20!
    // Wait: SurfaceCommit cannot reuse the same buffer before BufferReleased, so send 20 invalid/valid calls? Even simpler: 20 `Bind`? No, `MAX_SESSION_OBJECTS = 32` -> 20 `CreateBuffer`? Or just 20 `Sync` / `Hello`? Wait: `Hello` twice is a violation! Let's send 14 `CreateSurface` calls (quotas allow 16!) on A, and 2 `CreateSurface` calls on B!
    for i in 0..14_u32 {
        host.transport.push_call(
            conn_a,
            encode_req(
                ObjectId::SESSION,
                Request::CreateSurface {
                    queued_before: 0,
                    new_id: oid(10 + i),
                    version: 1,
                },
            ),
            None,
        );
    }
    for i in 0..2_u32 {
        host.transport.push_call(
            conn_b,
            encode_req(
                ObjectId::SESSION,
                Request::CreateSurface {
                    queued_before: 0,
                    new_id: oid(10 + i),
                    version: 1,
                },
            ),
            None,
        );
    }

    // Also push an input key press + stop key press at Priority 0/1!
    host.inputs[0].records.extend([
        InputRecord {
            time: MonoTime::from_nanos(100),
            body: RecordBody::Key {
                usage: DEFAULT_STOP_KEY,
                state: KeyState::Press,
            },
        },
        InputRecord {
            time: MonoTime::from_nanos(100),
            body: RecordBody::Key {
                usage: HidUsage::new(0x07, 0x04),
                state: KeyState::Press,
            },
        },
        InputRecord {
            time: MonoTime::from_nanos(100),
            body: RecordBody::PacketEnd,
        },
    ]);

    let r1 = loop_srv.step_round(&mut host);
    // Round 1 processes Priority 0+1 first, then at most REQ_PER_ROUND (8) on A + 2 on B = 10 frames!
    assert_eq!(r1.priority0_events, 1);
    assert_eq!(r1.priority1_events, 1);
    assert_eq!(r1.priority2_frames, REQ_PER_ROUND + 2);
    assert_eq!(host.stop_port.requests.len(), 1);
    assert_eq!(host.transport.conns[&conn_b].replies.len(), 2);
    assert_eq!(host.transport.conns[&conn_a].replies.len(), REQ_PER_ROUND);

    // Round 2 finishes A's remaining 6 frames
    let r2 = loop_srv.step_round(&mut host);
    assert_eq!(r2.priority2_frames, 6);
    assert_eq!(host.transport.conns[&conn_a].replies.len(), 14);
}

#[test]
fn sliced_copy_sliced_compose_and_copy_fault_buffer_fault_72() {
    // 256 x 128 = 32,768 px => 2 slices of SLICE_PX (16,384)
    let w = 256_u32;
    let h = 128_u32;
    let caps = DisplayCapabilities {
        vblank: true,
        released: true,
        max_scanouts: 2,
        panel_power: false,
    };
    let mut host = MockHost::new(
        w,
        h,
        caps,
        PixelFormatSet::from_format(PixelFormat::Xrgb8888),
    );
    let cfg = ServerLoopConfig::default();
    let pt = PolicyTable::new(cfg.base_config.quotas)
        .with_peer(PeerId(1), SessionRole::APPLICATION, None)
        .with_peer(PeerId(2), SessionRole::APPLICATION, None);
    let mut loop_srv = ServerLoop::new(
        cfg,
        pt,
        FullscreenPolicy {
            width: w,
            height: h,
        },
        &mut host,
    )
    .unwrap();

    // Commit an Rgb565 buffer filled with orange-ish pixel (R=248, G=128, B=16) -> 0xF412 little-endian [0x12, 0xF4]
    let rgb565_pixel = [0x02_u8, 0xEC];
    let pixels = rgb565_pixel.repeat((w * h) as usize);
    let (conn, mem_id) = setup_session_with_view(
        &mut host,
        &mut loop_srv,
        PeerId(1),
        w,
        h,
        PixelFormat::Rgb565,
        pixels,
    );

    let mut dmg = DamageRectList::new();
    dmg.push(RawDamageRect {
        x: 0,
        y: 0,
        width: w,
        height: h,
    })
    .unwrap();
    host.transport.push_queued(
        conn,
        encode_req(
            oid(4),
            Request::SurfaceCommit {
                seq: 1,
                buffer: oid(6),
                damage: dmg,
            },
        ),
    );

    // Finish initial scene frame + Commit #1 cleanly so Commit #2 starts from idle.
    loop_srv.run_until_idle(&mut host, 16);
    host.displays[0].complete_commit(OutputId(0), 100);
    loop_srv.run_until_idle(&mut host, 16);
    host.displays[0].complete_commit(OutputId(0), 150);
    loop_srv.run_until_idle(&mut host, 16);
    while host.transport.pop_event(conn).is_some() {}
    host.displays[0].commits.clear();

    // Commit #2: whole 256x128 = 2 * SLICE_PX
    assert_eq!(w * h, SLICE_PX * 2);
    host.transport.push_queued(
        conn,
        encode_req(
            oid(4),
            Request::SurfaceCommit {
                seq: 2,
                buffer: oid(6),
                damage: dmg,
            },
        ),
    );

    // Round 1: Priority 2 processes Commit #2; Priority 3 does copy slice 1/2 (0 compose slices!)
    let r1 = loop_srv.step_round(&mut host);
    assert_eq!(r1.priority2_frames, 1);
    assert_eq!(r1.priority3_copy_slices, 1);
    assert_eq!(r1.priority3_compose_slices, 0);
    assert!(host.transport.pop_event(conn).is_none());

    // Round 2: Priority 3 does copy slice 2/2 -> completes copy & enqueues BufferReleased!
    let r2 = loop_srv.step_round(&mut host);
    assert_eq!(r2.priority3_copy_slices, 1);
    assert_eq!(r2.priority3_compose_slices, 0);
    let rel_evt = decode_evt(
        &host.transport.pop_event(conn).unwrap(),
        InterfaceId::Buffer,
    );
    assert_eq!(rel_evt, Event::BufferReleased { commit_seq: 2 });

    // Round 3: Priority 3 does compose slice 1/2
    let r3 = loop_srv.step_round(&mut host);
    assert_eq!(r3.priority3_copy_slices, 0);
    assert_eq!(r3.priority3_compose_slices, 1);
    assert!(host.displays[0].commits.is_empty());

    // Round 4: Priority 3 does compose slice 2/2 -> writes scanout & commits Xrgb8888!
    let r4 = loop_srv.step_round(&mut host);
    assert_eq!(r4.priority3_compose_slices, 1);
    assert_eq!(host.displays[0].commits.len(), 1);
    let (_, scan_id, _, _) = host.displays[0].commits[0];
    let scan = &host.displays[0].scanouts[&scan_id];
    // Verify Rgb565 -> Rgba8Premul -> Xrgb8888 matches kosmo_types::convert!
    let mut expected_rgba = [0_u8; 4];
    let mut expected_xrgb = [0_u8; 4];
    convert(
        BufferDesc::new(1, 1, 2, PixelFormat::Rgb565).unwrap(),
        &rgb565_pixel,
        DamageRect::new(0, 0, 1, 1).unwrap(),
        BufferDesc::new(1, 1, 4, PixelFormat::Rgba8Premul).unwrap(),
        &mut expected_rgba,
        0,
        0,
    )
    .unwrap();
    convert(
        BufferDesc::new(1, 1, 4, PixelFormat::Rgba8Premul).unwrap(),
        &expected_rgba,
        DamageRect::new(0, 0, 1, 1).unwrap(),
        BufferDesc::new(1, 1, 4, PixelFormat::Xrgb8888).unwrap(),
        &mut expected_xrgb,
        0,
        0,
    )
    .unwrap();
    assert_eq!(&scan.pixels[0..4], &expected_xrgb);

    // Complete commit so cursor & scanout are clean, then test CopyFault -> BufferFault(72)!
    host.displays[0].complete_commit(OutputId(0), 200);
    loop_srv.step_round(&mut host);
    host.transport.faulted_mems.insert(mem_id);
    host.transport.push_queued(
        conn,
        encode_req(
            oid(4),
            Request::SurfaceCommit {
                seq: 3,
                buffer: oid(6),
                damage: dmg,
            },
        ),
    );
    loop_srv.run_until_idle(&mut host, 8);
    let viol = decode_evt(
        &host.transport.pop_event(conn).unwrap(),
        InterfaceId::Session,
    );
    assert_eq!(
        viol,
        Event::Violation {
            reason: ViolationReason::BufferFault,
            opcode: kosmo_proto::surface_req::COMMIT,
            object: oid(6).get(),
        }
    );
    assert_eq!(ViolationReason::BufferFault.code(), 72);
    assert_eq!(loop_srv.live_connection_count(), 0);
    assert_eq!(loop_srv.buffer_memory_count(), 0);
    assert_eq!(host.transport.dropped_mems, 1);
}

#[test]
fn subset_degraded_sb07_to_sb11_behavior() {
    // SB07 (!vblank), SB08 (!released), SB09 (max_scanouts == 1), SB10 (!panel_power), SB11 (Identity only)
    let mut host = MockHost::new(
        32,
        32,
        DisplayCapabilities::SUBSET_PROFILE,
        PixelFormatSet::from_format(PixelFormat::Rgba8Premul),
    );
    let cfg = ServerLoopConfig::default();
    let pt = PolicyTable::new(cfg.base_config.quotas)
        .with_peer(PeerId(1), SessionRole::APPLICATION, None)
        .with_peer(PeerId(2), SessionRole::APPLICATION, None);
    let mut loop_srv = ServerLoop::new(
        cfg,
        pt,
        FullscreenPolicy {
            width: 32,
            height: 32,
        },
        &mut host,
    )
    .unwrap();

    // SB10: set_output_power succeeds as no-op without calling DisplayDevice::set_power
    assert!(
        loop_srv
            .set_output_power(&mut host.displays, 0, PanelPower::Standby)
            .is_ok()
    );
    assert_eq!(host.displays[0].power_calls, 0);

    // SB09: only 1 scanout allocated
    assert_eq!(host.displays[0].scanouts.len(), 1);

    // Connect client & trigger 2 consecutive commits without Vblank and without Released
    let pixels = [10_u8, 20, 30, 255].repeat(32 * 32);
    let (conn, _) = setup_session_with_view(
        &mut host,
        &mut loop_srv,
        PeerId(1),
        32,
        32,
        PixelFormat::Rgba8Premul,
        pixels,
    );

    // Frame 1 (initial view placement) is in flight after setup_session_with_view's run_until_idle
    assert_eq!(host.displays[0].commits.len(), 1);
    assert!(host.displays[0].in_flight.contains_key(&OutputId(0)));

    // Commit a buffer while frame 1 commit is still in flight: SB09 must NOT write_scanout or commit yet!
    let writes_before = host.displays[0].write_calls;
    let mut dmg = DamageRectList::new();
    dmg.push(RawDamageRect {
        x: 0,
        y: 0,
        width: 32,
        height: 32,
    })
    .unwrap();
    host.transport.push_queued(
        conn,
        encode_req(
            oid(4),
            Request::SurfaceCommit {
                seq: 1,
                buffer: oid(6),
                damage: dmg,
            },
        ),
    );
    loop_srv.run_until_idle(&mut host, 8);
    // Copy finished (writes_before untouched!), composite waited because in-flight commit hasn't Completed
    assert_eq!(host.displays[0].write_calls, writes_before);
    assert_eq!(host.displays[0].commits.len(), 1);

    // SB07 + SB08: deliver Completed (NO Vblank, NO Released) -> frame 2 composites and commits!
    host.displays[0].complete_commit(OutputId(0), 1000);
    loop_srv.run_until_idle(&mut host, 8);
    assert_eq!(host.displays[0].commits.len(), 2);
    assert_eq!(
        loop_srv.output_frame_state(0).unwrap().period_ns(),
        16_666_667
    );

    // Also test SB08 with max_scanouts == 2 & !released: 2nd Completed releases 1st scanout
    let mut host2 = MockHost::new(
        32,
        32,
        DisplayCapabilities {
            vblank: false,
            released: false,
            max_scanouts: 2,
            panel_power: false,
        },
        PixelFormatSet::from_format(PixelFormat::Rgba8Premul),
    );
    let cfg2 = ServerLoopConfig::default();
    let pt2 = PolicyTable::new(cfg2.base_config.quotas).with_peer(
        PeerId(1),
        SessionRole::APPLICATION,
        None,
    );
    let mut loop2 = ServerLoop::new(
        cfg2,
        pt2,
        FullscreenPolicy {
            width: 32,
            height: 32,
        },
        &mut host2,
    )
    .unwrap();
    let (conn2, _) = setup_session_with_view(
        &mut host2,
        &mut loop2,
        PeerId(1),
        32,
        32,
        PixelFormat::Rgba8Premul,
        [20_u8, 40, 60, 255].repeat(32 * 32),
    );
    host2.displays[0].complete_commit(OutputId(0), 100);
    for seq in 1..=3_u64 {
        host2.transport.push_queued(
            conn2,
            encode_req(
                oid(4),
                Request::SurfaceCommit {
                    seq,
                    buffer: oid(6),
                    damage: dmg,
                },
            ),
        );
        loop2.run_until_idle(&mut host2, 8);
        while host2.transport.pop_event(conn2).is_some() {}
        host2.displays[0].complete_commit(OutputId(0), 200 + seq * 100);
        loop2.run_until_idle(&mut host2, 8);
    }
    // 1 initial + 3 commits = 4 commits succeeded using 2 scanouts with 0 Released events!
    assert_eq!(host2.displays[0].commits.len(), 4);
}

#[test]
fn ho01_holder_lost_and_epoch_changed_handover_preserves_server_epoch_and_focus_gen() {
    let caps = DisplayCapabilities {
        vblank: true,
        released: true,
        max_scanouts: 2,
        panel_power: false,
    };
    let mut host = MockHost::new(
        64,
        48,
        caps,
        PixelFormatSet::from_format(PixelFormat::Rgba8Premul),
    );
    let cfg = ServerLoopConfig::default();
    let pt = PolicyTable::new(cfg.base_config.quotas)
        .with_peer(PeerId(1), SessionRole::APPLICATION, None)
        .with_peer(PeerId(2), SessionRole::APPLICATION, None);
    let mut loop_srv = ServerLoop::new(
        cfg,
        pt,
        FullscreenPolicy {
            width: 64,
            height: 48,
        },
        &mut host,
    )
    .unwrap();

    let (conn, _) = setup_session_with_view(
        &mut host,
        &mut loop_srv,
        PeerId(1),
        64,
        48,
        PixelFormat::Rgba8Premul,
        [100_u8, 150, 200, 255].repeat(64 * 48),
    );
    host.displays[0].complete_commit(OutputId(0), 100);
    loop_srv.run_until_idle(&mut host, 8);
    let focus_gen_before = loop_srv.core().focus_generation();
    let server_epoch_before = loop_srv.core().focus().epoch();

    // 1. Trigger HolderLost: server marks display unheld, stops compositing/writing/committing
    host.displays[0].held = false;
    host.displays[0]
        .events
        .push_back(DisplayEvent::holder_lost());
    let writes_at_loss = host.displays[0].write_calls;
    let commits_at_loss = host.displays[0].commit_calls;

    // Client commits + input + stop key still work while display is unheld!
    let mut dmg = DamageRectList::new();
    dmg.push(RawDamageRect {
        x: 0,
        y: 0,
        width: 16,
        height: 16,
    })
    .unwrap();
    host.transport.push_queued(
        conn,
        encode_req(
            oid(4),
            Request::SurfaceCommit {
                seq: 1,
                buffer: oid(6),
                damage: dmg,
            },
        ),
    );
    host.inputs[0].records.extend([
        InputRecord {
            time: MonoTime::from_nanos(200),
            body: RecordBody::Key {
                usage: DEFAULT_STOP_KEY,
                state: KeyState::Press,
            },
        },
        InputRecord {
            time: MonoTime::from_nanos(201),
            body: RecordBody::Key {
                usage: HidUsage::new(0x07, 0x04),
                state: KeyState::Press,
            },
        },
        InputRecord {
            time: MonoTime::from_nanos(201),
            body: RecordBody::PacketEnd,
        },
    ]);
    loop_srv.run_until_idle(&mut host, 8);

    assert!(!loop_srv.is_display_held(0));
    assert_eq!(host.displays[0].write_calls, writes_at_loss);
    assert_eq!(host.displays[0].commit_calls, commits_at_loss);
    assert_eq!(host.stop_port.requests.len(), 1);
    // Client got KeyboardKey + BufferReleased (copy still completes even while display is unheld!)
    let mut got_key = false;
    while let Some(ev) = host.transport.pop_event(conn) {
        if decode_with_interface(&ev, InterfaceId::Keyboard, 1, Direction::Event)
            .is_ok_and(|(_, m)| matches!(m, Message::Event(Event::KeyboardKey { .. })))
        {
            got_key = true;
        }
    }
    assert!(got_key);

    // 2. Trigger EpochChanged(2): server re-reads info(), reallocates scanouts, composites whole output,
    // and commits whole output damage; server Epoch and FocusGen unchanged!
    let new_epoch = DeviceEpoch::new(2).unwrap();
    host.displays[0].held = true;
    host.displays[0].epoch = new_epoch;
    host.displays[0].in_flight.clear();
    host.displays[0].commits.clear();
    host.displays[0]
        .events
        .push_back(DisplayEvent::epoch_changed(new_epoch));
    loop_srv.run_until_idle(&mut host, 8);

    assert!(loop_srv.is_display_held(0));
    assert_eq!(loop_srv.display_epoch(0), Some(new_epoch));
    assert_eq!(host.displays[0].commits.len(), 1);
    let (_, scan_id, ref committed_damage, _) = host.displays[0].commits[0];
    assert_eq!(host.displays[0].scanouts[&scan_id].info.epoch, new_epoch);
    assert_eq!(
        committed_damage.as_slice(),
        &[ScanoutRect::new(0, 0, 64, 48)]
    );
    assert_eq!(loop_srv.core().focus_generation(), focus_gen_before);
    assert_eq!(loop_srv.core().focus().epoch(), server_epoch_before);
}

#[test]
fn queued_requests_drain_before_synchronous_call_with_queued_before() {
    let caps = DisplayCapabilities {
        vblank: true,
        released: true,
        max_scanouts: 2,
        panel_power: false,
    };
    let mut host = MockHost::new(
        64,
        48,
        caps,
        PixelFormatSet::from_format(PixelFormat::Rgba8Premul),
    );
    let cfg = ServerLoopConfig::default();
    let pt = PolicyTable::new(cfg.base_config.quotas)
        .with_peer(PeerId(1), SessionRole::APPLICATION, None)
        .with_peer(PeerId(2), SessionRole::APPLICATION, None);
    let mut loop_srv = ServerLoop::new(
        cfg,
        pt,
        FullscreenPolicy {
            width: 64,
            height: 48,
        },
        &mut host,
    )
    .unwrap();

    let (conn, _) = setup_session_with_view(
        &mut host,
        &mut loop_srv,
        PeerId(1),
        64,
        48,
        PixelFormat::Rgba8Premul,
        vec![0; 64 * 48 * 4],
    );

    let mut dmg = DamageRectList::new();
    dmg.push(RawDamageRect {
        x: 0,
        y: 0,
        width: 16,
        height: 16,
    })
    .unwrap();

    // Push 2 queued requests AND 1 synchronous Call carrying `queued_before = 2` in the same round.
    host.transport.push_queued(
        conn,
        encode_req(
            oid(4),
            Request::SurfaceCommit {
                seq: 1,
                buffer: oid(6),
                damage: dmg,
            },
        ),
    );
    host.transport
        .push_queued(conn, encode_req(oid(3), Request::KeyboardDestroy));
    host.transport.push_call(
        conn,
        encode_req(
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 2,
                new_id: oid(10),
                version: 1,
            },
        ),
        None,
    );

    let r = loop_srv.step_round(&mut host);
    assert_eq!(r.priority2_frames, 3);
    assert_eq!(loop_srv.live_connection_count(), 1);
    let reply = decode_evt(
        &host.transport.pop_reply(conn).unwrap(),
        InterfaceId::Session,
    );
    assert_eq!(
        reply,
        Event::Reply {
            status: ReplyStatus::Ok,
            detail: 0,
        }
    );
}

#[test]
fn wire_header_events_taken_syncs_before_surface_commit_and_buffer_destroy() {
    let caps = DisplayCapabilities {
        vblank: true,
        released: true,
        max_scanouts: 2,
        panel_power: false,
    };
    let mut host = MockHost::new(
        64,
        48,
        caps,
        PixelFormatSet::from_format(PixelFormat::Rgba8Premul),
    );
    host.transport.wire_header_cursor_mode = true;
    let cfg = ServerLoopConfig::default();
    let pt = PolicyTable::new(cfg.base_config.quotas)
        .with_peer(PeerId(1), SessionRole::APPLICATION, None)
        .with_peer(PeerId(2), SessionRole::APPLICATION, None);
    let mut loop_srv = ServerLoop::new(
        cfg,
        pt,
        FullscreenPolicy {
            width: 64,
            height: 48,
        },
        &mut host,
    )
    .unwrap();

    let (conn, _) = setup_session_with_view(
        &mut host,
        &mut loop_srv,
        PeerId(1),
        64,
        48,
        PixelFormat::Rgba8Premul,
        vec![0; 64 * 48 * 4],
    );

    let mut dmg = DamageRectList::new();
    dmg.push(RawDamageRect {
        x: 0,
        y: 0,
        width: 16,
        height: 16,
    })
    .unwrap();

    // Commit #1 -> BufferReleased
    host.transport.push_queued(
        conn,
        encode_req(
            oid(4),
            Request::SurfaceCommit {
                seq: 1,
                buffer: oid(6),
                damage: dmg,
            },
        ),
    );
    loop_srv.run_until_idle(&mut host, 16);
    let rel1 = decode_evt(
        &host.transport.pop_event(conn).unwrap(),
        InterfaceId::Buffer,
    );
    assert_eq!(rel1, Event::BufferReleased { commit_seq: 1 });

    // `events_taken(conn)` on the transport has NOT advanced yet (wire-header semantics)!
    // Immediately send SurfaceCommit #2 on the same buffer.
    host.transport.push_queued(
        conn,
        encode_req(
            oid(4),
            Request::SurfaceCommit {
                seq: 2,
                buffer: oid(6),
                damage: dmg,
            },
        ),
    );
    loop_srv.run_until_idle(&mut host, 16);
    assert_eq!(loop_srv.live_connection_count(), 1);
    let rel2 = decode_evt(
        &host.transport.pop_event(conn).unwrap(),
        InterfaceId::Buffer,
    );
    assert_eq!(rel2, Event::BufferReleased { commit_seq: 2 });

    // Immediately send BufferDestroy right after consuming BufferReleased #2.
    host.transport
        .push_queued(conn, encode_req(oid(6), Request::BufferDestroy));
    loop_srv.run_until_idle(&mut host, 16);
    assert_eq!(loop_srv.live_connection_count(), 1);
    let sess_id = loop_srv.core().open_session_ids()[0];
    assert_eq!(
        loop_srv
            .core()
            .session(sess_id)
            .unwrap()
            .pending_release_obligations(),
        0
    );
    assert_eq!(loop_srv.core().used_buffer_count(sess_id), 0);
    assert_eq!(loop_srv.buffer_memory_count(), 0);
}

#[test]
fn mid_copy_app_view_destroy_and_surface_destroy_release_buffer_and_refund_quota() {
    let w = 256_u32;
    let h = 128_u32;
    assert_eq!(w * h, SLICE_PX * 2);
    let caps = DisplayCapabilities {
        vblank: true,
        released: true,
        max_scanouts: 2,
        panel_power: false,
    };
    let mut host = MockHost::new(
        w,
        h,
        caps,
        PixelFormatSet::from_format(PixelFormat::Rgba8Premul),
    );
    let cfg = ServerLoopConfig::default();
    let pt = PolicyTable::new(cfg.base_config.quotas)
        .with_peer(PeerId(1), SessionRole::APPLICATION, None)
        .with_peer(PeerId(2), SessionRole::APPLICATION, None);
    let mut loop_srv = ServerLoop::new(
        cfg,
        pt,
        FullscreenPolicy {
            width: w,
            height: h,
        },
        &mut host,
    )
    .unwrap();

    let (conn, _) = setup_session_with_view(
        &mut host,
        &mut loop_srv,
        PeerId(1),
        w,
        h,
        PixelFormat::Rgba8Premul,
        vec![0xFF; (w * h * 4) as usize],
    );
    // Complete initial scene commit so Priority 3 is clean.
    host.displays[0].complete_commit(OutputId(0), 50);
    loop_srv.run_until_idle(&mut host, 8);

    let mut dmg = DamageRectList::new();
    dmg.push(RawDamageRect {
        x: 0,
        y: 0,
        width: w,
        height: h,
    })
    .unwrap();

    // 1. Commit multi-slice buffer, run 1 copy slice, then destroy AppView mid-copy.
    host.transport.push_queued(
        conn,
        encode_req(
            oid(4),
            Request::SurfaceCommit {
                seq: 1,
                buffer: oid(6),
                damage: dmg,
            },
        ),
    );
    let r1 = loop_srv.step_round(&mut host);
    assert_eq!(r1.priority3_copy_slices, 1);

    host.transport
        .push_queued(conn, encode_req(oid(5), Request::AppViewDestroy));
    loop_srv.run_until_idle(&mut host, 16);

    let mut got_rel1 = false;
    while let Some(bytes) = host.transport.pop_event(conn) {
        if decode_with_interface(&bytes, InterfaceId::Buffer, 1, Direction::Event).is_ok_and(
            |(_, m)| matches!(m, Message::Event(Event::BufferReleased { commit_seq: 1 })),
        ) {
            got_rel1 = true;
        }
    }
    assert!(got_rel1, "expected BufferReleased(1) after AppViewDestroy");

    // Destroy buffer and surface, verify 0 obligations & 0 quota leak.
    host.transport
        .push_queued(conn, encode_req(oid(6), Request::BufferDestroy));
    host.transport
        .push_queued(conn, encode_req(oid(4), Request::SurfaceDestroy));
    loop_srv.run_until_idle(&mut host, 16);

    let sess_id = loop_srv.core().open_session_ids()[0];
    assert_eq!(
        loop_srv
            .core()
            .session(sess_id)
            .unwrap()
            .pending_release_obligations(),
        0
    );
    assert_eq!(loop_srv.core().used_view_count(sess_id), 0);
    assert_eq!(loop_srv.core().used_buffer_count(sess_id), 0);
    assert_eq!(loop_srv.core().used_buffer_bytes(sess_id), 0);
    assert_eq!(loop_srv.buffer_memory_count(), 0);

    // 2. Also test SurfaceDestroy mid-copy on a second session.
    host.displays[0].complete_commit(OutputId(0), 100);
    loop_srv.run_until_idle(&mut host, 8);

    let (conn2, _) = setup_session_with_view(
        &mut host,
        &mut loop_srv,
        PeerId(2),
        w,
        h,
        PixelFormat::Rgba8Premul,
        vec![0xAA; (w * h * 4) as usize],
    );
    host.displays[0].complete_commit(OutputId(0), 150);
    loop_srv.run_until_idle(&mut host, 8);

    host.transport.push_queued(
        conn2,
        encode_req(
            oid(4),
            Request::SurfaceCommit {
                seq: 1,
                buffer: oid(6),
                damage: dmg,
            },
        ),
    );
    let r2 = loop_srv.step_round(&mut host);
    assert_eq!(r2.priority3_copy_slices, 1);

    host.transport
        .push_queued(conn2, encode_req(oid(4), Request::SurfaceDestroy));
    loop_srv.run_until_idle(&mut host, 16);

    let mut got_rel2 = false;
    while let Some(bytes) = host.transport.pop_event(conn2) {
        if decode_with_interface(&bytes, InterfaceId::Buffer, 1, Direction::Event).is_ok_and(
            |(_, m)| matches!(m, Message::Event(Event::BufferReleased { commit_seq: 1 })),
        ) {
            got_rel2 = true;
        }
    }
    assert!(got_rel2, "expected BufferReleased(1) after SurfaceDestroy");

    host.transport
        .push_queued(conn2, encode_req(oid(6), Request::BufferDestroy));
    loop_srv.run_until_idle(&mut host, 16);

    let sess_id2 = loop_srv.core().open_session_ids()[1];
    assert_eq!(
        loop_srv
            .core()
            .session(sess_id2)
            .unwrap()
            .pending_release_obligations(),
        0
    );
    assert_eq!(loop_srv.core().used_view_count(sess_id2), 0);
    assert_eq!(loop_srv.core().used_buffer_count(sess_id2), 0);
    assert_eq!(loop_srv.core().used_buffer_bytes(sess_id2), 0);
    assert_eq!(loop_srv.buffer_memory_count(), 0);
}

#[test]
fn priority2_round_robin_rotates_across_three_connections() {
    let caps = DisplayCapabilities {
        vblank: true,
        released: true,
        max_scanouts: 2,
        panel_power: false,
    };
    let mut host = MockHost::new(
        64,
        48,
        caps,
        PixelFormatSet::from_format(PixelFormat::Rgba8Premul),
    );
    let cfg = ServerLoopConfig::default();
    let pt = PolicyTable::new(cfg.base_config.quotas)
        .with_peer(PeerId(1), SessionRole::APPLICATION, None)
        .with_peer(PeerId(2), SessionRole::APPLICATION, None)
        .with_peer(PeerId(3), SessionRole::APPLICATION, None);
    let mut loop_srv = ServerLoop::new(
        cfg,
        pt,
        FullscreenPolicy {
            width: 64,
            height: 48,
        },
        &mut host,
    )
    .unwrap();

    let (conn_a, _) = setup_session_with_view(
        &mut host,
        &mut loop_srv,
        PeerId(1),
        64,
        48,
        PixelFormat::Rgba8Premul,
        vec![0; 64 * 48 * 4],
    );
    let (conn_b, _) = setup_session_with_view(
        &mut host,
        &mut loop_srv,
        PeerId(2),
        64,
        48,
        PixelFormat::Rgba8Premul,
        vec![0; 64 * 48 * 4],
    );
    let (conn_c, _) = setup_session_with_view(
        &mut host,
        &mut loop_srv,
        PeerId(3),
        64,
        48,
        PixelFormat::Rgba8Premul,
        vec![0; 64 * 48 * 4],
    );

    // Run 4 rounds with 1 request per connection; verify [A, B, C] -> [B, C, A] -> [C, A, B] -> [A, B, C].
    let expected_orders = [
        [conn_a, conn_b, conn_c],
        [conn_b, conn_c, conn_a],
        [conn_c, conn_a, conn_b],
        [conn_a, conn_b, conn_c],
    ];
    for (round_idx, expected) in expected_orders.iter().enumerate() {
        host.transport.dispatch_order.clear();
        for conn in [conn_a, conn_b, conn_c] {
            host.transport.push_call(
                conn,
                encode_req(
                    ObjectId::SESSION,
                    Request::CreateSurface {
                        queued_before: 0,
                        new_id: oid(20 + round_idx as u32),
                        version: 1,
                    },
                ),
                None,
            );
        }
        let r = loop_srv.step_round(&mut host);
        assert_eq!(r.priority2_frames, 3);
        assert_eq!(host.transport.dispatch_order.as_slice(), expected);
    }
}

#[test]
fn initial_events_posted_before_reply_order() {
    let caps = DisplayCapabilities {
        vblank: true,
        released: true,
        max_scanouts: 2,
        panel_power: false,
    };
    let mut host = MockHost::new(
        64,
        48,
        caps,
        PixelFormatSet::from_format(PixelFormat::Rgba8Premul),
    );
    let cfg = ServerLoopConfig::default();
    let pt = PolicyTable::new(cfg.base_config.quotas)
        .with_peer(PeerId(1), SessionRole::APPLICATION, None)
        .with_peer(PeerId(2), SessionRole::APPLICATION, None);
    let mut loop_srv = ServerLoop::new(
        cfg,
        pt,
        FullscreenPolicy {
            width: 64,
            height: 48,
        },
        &mut host,
    )
    .unwrap();

    let conn = host.transport.connect(PeerId(1));
    for frame in [
        encode_req(
            ObjectId::SESSION,
            Request::Hello {
                queued_before: 0,
                major: PROTOCOL_MAJOR,
                session_version: 1,
            },
        ),
        encode_req(
            ObjectId::SESSION,
            Request::Bind {
                queued_before: 0,
                interface: InterfaceId::Seat.number(),
                new_id: oid(2),
                version: 1,
            },
        ),
        encode_req(
            oid(2),
            Request::SeatGetKeyboard {
                queued_before: 0,
                new_id: oid(3),
                version: 1,
            },
        ),
        encode_req(
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 0,
                new_id: oid(4),
                version: 1,
            },
        ),
    ] {
        host.transport.push_call(conn, frame, None);
    }
    loop_srv.run_until_idle(&mut host, 16);
    host.transport.io_ops.clear();

    host.transport.push_call(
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
    loop_srv.step_round(&mut host);

    let post_configure_idx = host
        .transport
        .io_ops
        .iter()
        .position(|op| {
            matches!(
                op,
                TransportIoOp::Post(c, bytes)
                    if *c == conn
                        && matches!(
                            decode_evt(bytes, InterfaceId::AppView),
                            Event::AppViewConfigure { .. }
                        )
            )
        })
        .expect("AppViewConfigure should be posted");
    let reply_idx = host
        .transport
        .io_ops
        .iter()
        .position(|op| {
            matches!(
                op,
                TransportIoOp::Reply(c, bytes)
                    if *c == conn
                        && matches!(
                            decode_evt(bytes, InterfaceId::Session),
                            Event::Reply {
                                status: ReplyStatus::Ok,
                                ..
                            }
                        )
            )
        })
        .expect("CreateAppView Reply should be sent");
    assert!(
        post_configure_idx < reply_idx,
        "expected AppViewConfigure post ({post_configure_idx}) before CreateAppView reply ({reply_idx})"
    );
}

#[test]
fn sb07_next_deadline_never_stale_and_stop_port_full_and_epoch_alloc_failure() {
    // 256 x 192 = 3 * SLICE_PX compose slices on !vblank output
    let w = 256_u32;
    let h = 192_u32;
    assert_eq!(w * h, SLICE_PX * 3);
    let mut host = MockHost::new(
        w,
        h,
        DisplayCapabilities::SUBSET_PROFILE,
        PixelFormatSet::from_format(PixelFormat::Rgba8Premul),
    );
    let cfg = ServerLoopConfig::default();
    let pt = PolicyTable::new(cfg.base_config.quotas)
        .with_peer(PeerId(1), SessionRole::APPLICATION, None)
        .with_peer(PeerId(2), SessionRole::APPLICATION, None);
    let mut loop_srv = ServerLoop::new(
        cfg,
        pt,
        FullscreenPolicy {
            width: w,
            height: h,
        },
        &mut host,
    )
    .unwrap();

    // No pending damage yet -> None
    assert_eq!(loop_srv.next_deadline(host.now), None);

    // Connect and create view (queues scene dirty damage on output 0)
    let conn = host.transport.connect(PeerId(1));
    for frame in [
        encode_req(
            ObjectId::SESSION,
            Request::Hello {
                queued_before: 0,
                major: PROTOCOL_MAJOR,
                session_version: 1,
            },
        ),
        encode_req(
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 0,
                new_id: oid(2),
                version: 1,
            },
        ),
        encode_req(
            ObjectId::SESSION,
            Request::CreateAppView {
                queued_before: 0,
                new_id: oid(3),
                version: 1,
                surface: oid(2),
            },
        ),
    ] {
        host.transport.push_call(conn, frame, None);
    }

    // Slice 1/3 latches at now = 1_000_000
    host.now = MonoTime::from_nanos(1_000_000);
    let r1 = loop_srv.step_round(&mut host);
    assert_eq!(r1.priority3_compose_slices, 1);
    let first_due = loop_srv.next_deadline(host.now).unwrap();
    assert_eq!(first_due, MonoTime::from_nanos(1_000_000 + 16_666_667));
    assert!(first_due > host.now);

    // Advance host.now past first_due before slice 2/3 -> next_deadline must NEVER return <= now!
    host.now = MonoTime::from_nanos(25_000_000);
    assert_eq!(loop_srv.next_deadline(host.now), None);
    let r2 = loop_srv.step_round(&mut host);
    assert_eq!(r2.priority3_compose_slices, 1);
    let advanced_due = loop_srv.next_deadline(host.now).unwrap();
    assert!(advanced_due > host.now);

    // Slice 3/3 commits -> in_flight_commit is Some -> next_deadline returns None
    let r3 = loop_srv.step_round(&mut host);
    assert_eq!(r3.priority3_compose_slices, 1);
    assert!(host.displays[0].in_flight.contains_key(&OutputId(0)));
    assert_eq!(loop_srv.next_deadline(host.now), None);

    // Complete commit -> still None when idle
    host.displays[0].complete_commit(OutputId(0), 30_000_000);
    loop_srv.step_round(&mut host);
    assert_eq!(loop_srv.next_deadline(host.now), None);

    // Observation #1: StopPort::Full increments stop_port_full_count()
    host.stop_port.return_full = true;
    host.inputs[0].records.push_back(InputRecord {
        time: MonoTime::from_nanos(40_000_000),
        body: RecordBody::Key {
            usage: DEFAULT_STOP_KEY,
            state: KeyState::Press,
        },
    });
    loop_srv.step_round(&mut host);
    assert_eq!(loop_srv.stop_port_full_count(), 1);

    // Minor #4: EpochChanged where alloc_scanout fails keeps display unheld
    let new_epoch = DeviceEpoch::new(2).unwrap();
    host.displays[0].epoch = new_epoch;
    host.displays[0].fail_alloc_scanout = true;
    host.displays[0]
        .events
        .push_back(DisplayEvent::epoch_changed(new_epoch));
    loop_srv.step_round(&mut host);
    assert!(!loop_srv.is_display_held(0));
}

#[test]
fn double_buffered_scanout_preserves_lower_region_across_partial_commit() {
    struct TopStripAndFullscreenPolicy {
        width: u32,
        height: u32,
        top_strip_height: u32,
        views_seen: usize,
    }

    impl WindowPolicy for TopStripAndFullscreenPolicy {
        fn handle(&mut self, event: PolicyEvent, out: &mut Vec<PolicyDecision>) {
            if let PolicyEvent::ViewCreated { session, view, .. } = event {
                self.views_seen += 1;
                let rect = if self.views_seen == 1 {
                    PolicyRect::new(0, 0, self.width, self.height)
                } else {
                    PolicyRect::new(0, 0, self.width, self.top_strip_height)
                };
                out.push(PolicyDecision::Place {
                    view,
                    output: PolicyOutputId(0),
                    layer: PolicyLayer::Application,
                    rect,
                });
                out.push(PolicyDecision::SetFocus { view: Some(view) });
                out.push(PolicyDecision::SetForeground {
                    session: Some(session),
                });
            }
        }
    }

    let w = 64_u32;
    let h = 64_u32;
    let bar_h = 24_u32;
    let caps = DisplayCapabilities {
        vblank: true,
        released: true,
        max_scanouts: 2,
        panel_power: false,
    };
    let mut host = MockHost::new(
        w,
        h,
        caps,
        PixelFormatSet::from_format(PixelFormat::Rgba8Premul),
    );
    let cfg = ServerLoopConfig::default();
    let pt = PolicyTable::new(cfg.base_config.quotas)
        .with_peer(PeerId(1), SessionRole::APPLICATION, None)
        .with_peer(PeerId(2), SessionRole::APPLICATION, None);
    let mut loop_srv = ServerLoop::new(
        cfg,
        pt,
        TopStripAndFullscreenPolicy {
            width: w,
            height: h,
            top_strip_height: bar_h,
            views_seen: 0,
        },
        &mut host,
    )
    .unwrap();
    assert_eq!(host.displays[0].scanouts.len(), 2);

    let connect_and_create =
        |host: &mut MockHost, peer: PeerId, bw: u32, bh: u32, rgba: [u8; 4]| -> ConnId {
            let conn = host.transport.connect(peer);
            let pixels = rgba.repeat((bw * bh) as usize);
            host.transport.push_call(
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
            host.transport.push_call(
                conn,
                encode_req(
                    ObjectId::SESSION,
                    Request::CreateSurface {
                        queued_before: 0,
                        new_id: oid(2),
                        version: 1,
                    },
                ),
                None,
            );
            host.transport.push_call(
                conn,
                encode_req(
                    ObjectId::SESSION,
                    Request::CreateAppView {
                        queued_before: 0,
                        new_id: oid(3),
                        version: 1,
                        surface: oid(2),
                    },
                ),
                None,
            );
            host.transport.push_call(
                conn,
                encode_req(
                    ObjectId::SESSION,
                    Request::CreateBuffer {
                        queued_before: 0,
                        new_id: oid(4),
                        version: 1,
                        width: bw,
                        height: bh,
                        stride: bw * 4,
                        format: PixelFormat::Rgba8Premul,
                    },
                ),
                Some(pixels),
            );
            conn
        };

    let color_app_1 = [10_u8, 120, 220, 255];
    let color_bar_1 = [230_u8, 80, 40, 255];
    let color_app_2 = [40_u8, 200, 90, 255];
    let color_bar_2 = [200_u8, 40, 180, 255];

    let mut full_dmg = DamageRectList::new();
    full_dmg
        .push(RawDamageRect {
            x: 0,
            y: 0,
            width: w,
            height: h,
        })
        .unwrap();
    let mut bar_dmg = DamageRectList::new();
    bar_dmg
        .push(RawDamageRect {
            x: 0,
            y: 0,
            width: w,
            height: bar_h,
        })
        .unwrap();

    // Connect both clients and settle the initial black placement commit onto scanout 1.
    let conn_app = connect_and_create(&mut host, PeerId(1), w, h, color_app_1);
    let conn_bar = connect_and_create(&mut host, PeerId(2), w, bar_h, color_bar_1);
    loop_srv.run_until_idle(&mut host, 16);
    while host.transport.pop_reply(conn_app).is_some() {}
    while host.transport.pop_event(conn_app).is_some() {}
    while host.transport.pop_reply(conn_bar).is_some() {}
    while host.transport.pop_event(conn_bar).is_some() {}
    host.displays[0].complete_commit(OutputId(0), 100);
    loop_srv.run_until_idle(&mut host, 16);

    // 1. Commit fullscreen application view (y=0..64) into the alternate scanout.
    host.transport.push_queued(
        conn_app,
        encode_req(
            oid(2),
            Request::SurfaceCommit {
                seq: 1,
                buffer: oid(4),
                damage: full_dmg,
            },
        ),
    );
    loop_srv.run_until_idle(&mut host, 16);
    while host.transport.pop_event(conn_app).is_some() {}
    let (_, scan_after_app, _, _) = host.displays[0].commits.last().unwrap().clone();
    host.displays[0].complete_commit(OutputId(0), 200);
    loop_srv.run_until_idle(&mut host, 16);

    // 2. Commit partial top-strip view (y=0..24) into the other scanout without any placement flush.
    host.transport.push_queued(
        conn_bar,
        encode_req(
            oid(2),
            Request::SurfaceCommit {
                seq: 1,
                buffer: oid(4),
                damage: bar_dmg,
            },
        ),
    );
    loop_srv.run_until_idle(&mut host, 16);
    while host.transport.pop_event(conn_bar).is_some() {}
    let (_, scan_after_bar, _, _) = host.displays[0].commits.last().unwrap().clone();
    assert_ne!(
        scan_after_bar, scan_after_app,
        "double-buffered display should alternate scanout slots"
    );

    let px_at = |buf: &[u8], x: u32, y: u32| -> [u8; 4] {
        let off = ((y * w + x) * 4) as usize;
        [buf[off], buf[off + 1], buf[off + 2], buf[off + 3]]
    };

    let scan2 = &host.displays[0].scanouts[&scan_after_bar];
    assert_eq!(px_at(&scan2.pixels, 10, 10), color_bar_1);
    assert_eq!(
        px_at(&scan2.pixels, 10, 40),
        color_app_1,
        "partial top-strip commit must preserve lower application region on alternate scanout"
    );

    host.displays[0].complete_commit(OutputId(0), 400);
    loop_srv.run_until_idle(&mut host, 16);

    // 3. Update lower application region to color_app_2, then update top strip to color_bar_2.
    // The scanout reused for the top-strip commit must also receive color_app_2 (not stale color_app_1).
    host.transport.push_call(
        conn_app,
        encode_req(
            ObjectId::SESSION,
            Request::CreateBuffer {
                queued_before: 1,
                new_id: oid(5),
                version: 1,
                width: w,
                height: h,
                stride: w * 4,
                format: PixelFormat::Rgba8Premul,
            },
        ),
        Some(color_app_2.repeat((w * h) as usize)),
    );
    loop_srv.run_until_idle(&mut host, 16);
    while host.transport.pop_reply(conn_app).is_some() {}
    while host.transport.pop_event(conn_app).is_some() {}

    host.transport.push_queued(
        conn_app,
        encode_req(
            oid(2),
            Request::SurfaceCommit {
                seq: 2,
                buffer: oid(5),
                damage: full_dmg,
            },
        ),
    );
    loop_srv.run_until_idle(&mut host, 16);
    while host.transport.pop_event(conn_app).is_some() {}
    host.displays[0].complete_commit(OutputId(0), 500);
    loop_srv.run_until_idle(&mut host, 16);

    host.transport.push_call(
        conn_bar,
        encode_req(
            ObjectId::SESSION,
            Request::CreateBuffer {
                queued_before: 1,
                new_id: oid(5),
                version: 1,
                width: w,
                height: bar_h,
                stride: w * 4,
                format: PixelFormat::Rgba8Premul,
            },
        ),
        Some(color_bar_2.repeat((w * bar_h) as usize)),
    );
    loop_srv.run_until_idle(&mut host, 16);
    while host.transport.pop_reply(conn_bar).is_some() {}
    while host.transport.pop_event(conn_bar).is_some() {}

    host.transport.push_queued(
        conn_bar,
        encode_req(
            oid(2),
            Request::SurfaceCommit {
                seq: 2,
                buffer: oid(5),
                damage: bar_dmg,
            },
        ),
    );
    loop_srv.run_until_idle(&mut host, 16);
    let (_, scan_final, _, _) = host.displays[0].commits.last().unwrap().clone();
    let final_buf = &host.displays[0].scanouts[&scan_final];
    assert_eq!(px_at(&final_buf.pixels, 10, 10), color_bar_2);
    assert_eq!(
        px_at(&final_buf.pixels, 10, 40),
        color_app_2,
        "reused scanout must preserve previous lower-region update across partial top-strip commit"
    );
}

#[test]
#[allow(
    clippy::unwrap_used,
    reason = "test assertions on mock server loop and transport"
)]
fn ping_peer_cleans_up_dead_transport_and_returns_none_for_closed_peer() {
    let caps = DisplayCapabilities {
        vblank: true,
        released: true,
        max_scanouts: 2,
        panel_power: false,
    };
    let mut host = MockHost::new(
        64,
        48,
        caps,
        PixelFormatSet::from_format(PixelFormat::Rgba8Premul),
    );
    let cfg = ServerLoopConfig {
        reserved_keys: vec![ReservedKey {
            usage: DEFAULT_STOP_KEY,
            kind: ReservedKind::Stop,
        }],
        ..Default::default()
    };
    let peer = PeerId(10);
    let pt =
        PolicyTable::new(cfg.base_config.quotas).with_peer(peer, SessionRole::APPLICATION, None);
    let mut loop_srv = ServerLoop::new(
        cfg,
        pt,
        FullscreenPolicy {
            width: 64,
            height: 48,
        },
        &mut host,
    )
    .unwrap();

    let (conn, _mem_id) = setup_session_with_view(
        &mut host,
        &mut loop_srv,
        peer,
        64,
        48,
        PixelFormat::Rgba8Premul,
        vec![0xAA; 64 * 48 * 4],
    );
    assert_eq!(loop_srv.live_connection_count(), 1);
    assert_eq!(loop_srv.buffer_memory_count(), 1);
    assert_eq!(
        loop_srv.ping_peer(peer, MonoTime::from_nanos(1_000), false, &mut host),
        Some((false, 0, 0))
    );

    // Press a normal key while the session holds focus so a key-repeat timer is armed.
    host.now = MonoTime::from_nanos(1_500);
    host.inputs[0].records.push_back(InputRecord {
        time: host.now,
        body: RecordBody::Key {
            usage: HidUsage::new(0x07, 0x0004), // 'a'
            state: KeyState::Press,
        },
    });
    host.inputs[0].records.push_back(InputRecord {
        time: host.now,
        body: RecordBody::PacketEnd,
    });
    let _ = loop_srv.step_round(&mut host);
    assert!(
        loop_srv.next_deadline(host.now).is_some(),
        "pressed key must arm a repeat/long-press timer before disconnect"
    );

    // Close the underlying transport connection so ping_peer's outbound flush observes dead == true.
    let dropped_before = host.transport.dropped_mems;
    host.transport.close(conn);
    assert_eq!(
        loop_srv.ping_peer(peer, MonoTime::from_nanos(2_000), true, &mut host),
        None,
        "ping_peer must return None when outbound flush closes a dead session"
    );
    assert!(
        loop_srv.core().session_by_peer(peer).unwrap().is_closed(),
        "session must be marked closed after dead ping flush"
    );
    assert_eq!(loop_srv.live_connection_count(), 0);
    assert_eq!(
        loop_srv.buffer_memory_count(),
        0,
        "dead ping flush must immediately drop retained client buffer memories"
    );
    assert_eq!(host.transport.dropped_mems, dropped_before + 1);
    assert_eq!(
        loop_srv.next_deadline(MonoTime::from_nanos(2_000)),
        None,
        "focus change on dead ping close must notify input pipeline and cancel repeat timers"
    );

    // Subsequent queries or sends on the closed peer must return None rather than Some((false, 0, 0)).
    assert_eq!(
        loop_srv.ping_peer(peer, MonoTime::from_nanos(3_000), false, &mut host),
        None
    );
    assert_eq!(
        loop_srv.ping_peer(peer, MonoTime::from_nanos(3_000), true, &mut host),
        None
    );
}

#[test]
fn server_trace_points_table_matches_docs_one_to_one() {
    let doc_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../docs/features/display/server.md");
    let content = std::fs::read_to_string(&doc_path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", doc_path.display()));
    let section = content
        .split("## Server trace points")
        .nth(1)
        .expect("docs/features/display/server.md must contain `## Server trace points`");
    let section = section.split("\n## ").next().unwrap_or(section);

    let mut header: Option<Vec<String>> = None;
    let mut rows: Vec<[String; 4]> = Vec::new();
    let mut saw_separator = false;
    for line in section.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with('|') || !trimmed.ends_with('|') {
            if saw_separator && !rows.is_empty() {
                break;
            }
            continue;
        }
        let cells: Vec<&str> = trimmed
            .trim_matches('|')
            .split('|')
            .map(str::trim)
            .collect();
        if header.is_none() {
            header = Some(cells.iter().map(|s| (*s).to_string()).collect());
            continue;
        }
        if !saw_separator {
            assert_eq!(cells.len(), 4, "trace table separator must have 4 columns");
            assert!(
                cells
                    .iter()
                    .all(|cell| !cell.is_empty() && cell.chars().all(|c| c == '-' || c == ':')),
                "unexpected trace table separator row: {cells:?}"
            );
            saw_separator = true;
            continue;
        }
        assert_eq!(
            cells.len(),
            4,
            "every trace point row must have exactly 4 columns: {cells:?}"
        );
        let strip_ticks = |s: &str| s.trim_matches('`').to_string();
        rows.push([
            strip_ticks(cells[0]),
            strip_ticks(cells[1]),
            strip_ticks(cells[2]),
            strip_ticks(cells[3]),
        ]);
    }

    assert_eq!(
        header.as_deref(),
        Some(
            &[
                "Trace point".to_string(),
                "Clock".to_string(),
                "Correlation key".to_string(),
                "Stage / trace field".to_string(),
            ][..]
        ),
        "docs/features/display/server.md trace table header mismatch"
    );

    assert_eq!(
        rows.len(),
        kosmo_server::SERVER_TRACE_POINTS.len(),
        "docs/features/display/server.md trace point row count must match SERVER_TRACE_POINTS"
    );
    let mut seen_kinds = std::collections::BTreeSet::new();
    for (idx, (doc_row, spec)) in rows
        .iter()
        .zip(kosmo_server::SERVER_TRACE_POINTS.iter())
        .enumerate()
    {
        assert_eq!(
            spec.kind.name(),
            spec.name,
            "trace point #{idx} kind.name() must match descriptor name"
        );
        assert!(
            seen_kinds.insert(spec.kind as u8),
            "trace point #{idx} kind {:?} must be distinct",
            spec.kind
        );
        assert_eq!(
            doc_row[0], spec.name,
            "trace point #{idx} name mismatch between docs and SERVER_TRACE_POINTS"
        );
        assert_eq!(
            doc_row[1], spec.clock,
            "trace point #{idx} clock mismatch between docs and SERVER_TRACE_POINTS"
        );
        assert_eq!(
            doc_row[2], spec.correlation_key,
            "trace point #{idx} correlation_key mismatch between docs and SERVER_TRACE_POINTS"
        );
        assert_eq!(
            doc_row[3], spec.stage_and_trace,
            "trace point #{idx} stage_and_trace mismatch between docs and SERVER_TRACE_POINTS"
        );
    }
    assert_eq!(
        seen_kinds.len(),
        3,
        "all three trace point kinds must be present"
    );
}

#[test]
fn server_loop_broadcast_session_lost_flushes_v2_skips_v1_and_reclaims_dead() {
    let caps = DisplayCapabilities {
        vblank: true,
        released: true,
        max_scanouts: 2,
        panel_power: false,
    };
    let mut host = MockHost::new(
        64,
        48,
        caps,
        PixelFormatSet::from_format(PixelFormat::Rgba8Premul),
    );
    let cfg = ServerLoopConfig {
        base_config: kosmo_proto::ServerConfig::v0_v2(kosmo_types::Epoch::new(4)),
        ..ServerLoopConfig::default()
    };
    let p_v2_live = PeerId(41);
    let p_v2_dead = PeerId(42);
    let p_v1 = PeerId(43);
    let pt = PolicyTable::new(cfg.base_config.quotas)
        .with_peer(p_v2_live, SessionRole::APPLICATION, None)
        .with_peer(p_v2_dead, SessionRole::SHELL, None)
        .with_peer(p_v1, SessionRole::APPLICATION, None);
    let mut loop_srv = ServerLoop::new(
        cfg,
        pt,
        FullscreenPolicy {
            width: 64,
            height: 48,
        },
        &mut host,
    )
    .unwrap();

    let c_live = host.transport.connect(p_v2_live);
    let c_dead = host.transport.connect(p_v2_dead);
    let c_v1 = host.transport.connect(p_v1);
    let hello_v2 = encode_req(
        ObjectId::SESSION,
        Request::Hello {
            queued_before: 0,
            major: PROTOCOL_MAJOR,
            session_version: 2,
        },
    );
    let hello_v1 = encode_req(
        ObjectId::SESSION,
        Request::Hello {
            queued_before: 0,
            major: PROTOCOL_MAJOR,
            session_version: 1,
        },
    );
    host.transport.push_call(c_live, hello_v2.clone(), None);
    host.transport.push_call(c_dead, hello_v2, None);
    host.transport.push_call(c_v1, hello_v1, None);
    let _ = loop_srv.run_until_idle(&mut host, 32);
    assert_eq!(loop_srv.live_connection_count(), 3);

    // Mark c_dead closed at the transport layer so broadcast flush detects and reclaims it.
    host.transport.conns.get_mut(&c_dead).unwrap().closed = true;

    // Epoch 0 and mismatched epochs enqueue 0 sessions.
    assert_eq!(
        loop_srv.broadcast_session_lost(kosmo_types::Epoch::new(0), &mut host),
        0
    );
    assert_eq!(
        loop_srv.broadcast_session_lost(kosmo_types::Epoch::new(5), &mut host),
        0
    );
    // Matching current epoch enqueues on both open v2 sessions (c_live and c_dead), skips v1,
    // flushes c_live, and cleanly closes/reclaims c_dead.
    assert_eq!(
        loop_srv.broadcast_session_lost(kosmo_types::Epoch::new(4), &mut host),
        2
    );
    // Repeated broadcast on already-notified sessions is idempotent (0 enqueued).
    assert_eq!(
        loop_srv.broadcast_session_lost(kosmo_types::Epoch::new(4), &mut host),
        0
    );
    assert_eq!(loop_srv.live_connection_count(), 2);
    assert!(
        loop_srv
            .core()
            .session_by_peer(p_v2_dead)
            .unwrap()
            .is_closed()
    );

    let live_events = &host.transport.conns.get(&c_live).unwrap().events;
    let saw_lost = live_events.iter().any(|frame| {
        matches!(
            kosmo_proto::decode_with_interface(
                frame,
                InterfaceId::Session,
                2,
                kosmo_proto::Direction::Event,
            ),
            Ok((_, Message::Event(Event::SessionLost { epoch })))
                if epoch == kosmo_types::Epoch::new(4)
        )
    });
    assert!(
        saw_lost,
        "live v2 connection must receive flushed Session.Lost(4)"
    );
    assert!(
        host.transport.conns.get(&c_v1).unwrap().events.is_empty(),
        "v1 connection must receive no Session.Lost"
    );
}
