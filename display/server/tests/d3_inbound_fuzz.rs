//! D3 fixed-seed inbound fuzz tests (`FZ01`: 10,000 random inbound items;
//! `FZ02`: 1,000 mutated valid inbound sequences).

use std::collections::{BTreeMap, VecDeque};

use kosmo_focus::ReservedKind;
use kosmo_proto::{
    DamageRectList, InterfaceId, MAX_FRAME, Message, ObjectId, PROTOCOL_MAJOR, RawDamageRect,
    Request, SessionRole, encode_message,
};
use kosmo_server::{
    Accepted, Call, CommitId, ConnId, CopyFault, CopySource, DEFAULT_STOP_KEY, DeviceEpoch,
    DeviceError, DisplayCapabilities, DisplayDevice, DisplayEvent, DisplayInfo, DisplayMode,
    HostPartsMut, InputDevice, InputDeviceInfo, InputEvent, InputKind, LayoutHint, MAX_PRESSED,
    OutputId, OutputInfo, PanelPower, PeerId, PixelFormatSet, PolicyDecision, PolicyEvent,
    PolicyLayer, PolicyOutputId, PolicyRect, PolicyTable, ReservedKeyEntry, Scanout, ScanoutId,
    ScanoutRect, ServerHost, ServerLoop, ServerLoopConfig, ServerWaitEnd, SessionTransport,
    StopError, StopId, StopPort, StopReport, StopRequest, TransformSet, TransportError,
    WindowPolicy,
};
use kosmo_types::{FocusGen, HidUsage, InputRecord, KeyState, MonoTime, PixelFormat, RecordBody};

const FUZZ_INBOUND_RANDOM: usize = 10_000;
const FUZZ_INBOUND_MUTATED: usize = 1_000;

struct Xorshift64(u64);

impl Xorshift64 {
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn next_u32(&mut self) -> u32 {
        self.next_u64() as u32
    }

    fn range(&mut self, bound: usize) -> usize {
        (self.next_u64() as usize) % bound
    }
}

#[derive(Clone)]
struct FuzzMem {
    bytes: Vec<u8>,
}

struct FuzzDisplay {
    epoch: DeviceEpoch,
    caps: DisplayCapabilities,
    outputs: Vec<OutputInfo>,
    events: VecDeque<DisplayEvent>,
    next_scanout: u64,
    next_commit: u64,
}

impl FuzzDisplay {
    #[allow(clippy::unwrap_used, reason = "1 is a valid non-zero DeviceEpoch")]
    fn new() -> Self {
        Self {
            epoch: DeviceEpoch::new(1).unwrap(),
            caps: DisplayCapabilities {
                vblank: true,
                released: true,
                max_scanouts: 2,
                panel_power: false,
            },
            outputs: vec![OutputInfo {
                id: OutputId(0),
                mode: DisplayMode {
                    width: 32,
                    height: 32,
                    refresh_mhz: 60_000,
                },
                formats: PixelFormatSet::from_format(PixelFormat::Rgba8Premul),
                transforms: TransformSet::IDENTITY,
            }],
            events: VecDeque::new(),
            next_scanout: 1,
            next_commit: 1,
        }
    }
}

impl DisplayDevice for FuzzDisplay {
    fn info(&self) -> DisplayInfo {
        DisplayInfo {
            epoch: self.epoch,
            capabilities: self.caps,
            outputs: self.outputs.clone(),
        }
    }

    fn alloc_scanout(
        &mut self,
        output: OutputId,
        format: PixelFormat,
    ) -> Result<Scanout, DeviceError> {
        self.next_scanout += 1;
        Ok(Scanout {
            id: ScanoutId(self.next_scanout),
            output,
            epoch: self.epoch,
            width: 32,
            height: 32,
            stride: 32 * format.bytes_per_pixel(),
            format,
        })
    }

    fn write_scanout(
        &mut self,
        _scanout: ScanoutId,
        _rect: ScanoutRect,
        _src: &[u8],
        _src_stride: u32,
    ) -> Result<(), DeviceError> {
        Ok(())
    }

    fn commit(
        &mut self,
        _output: OutputId,
        _scanout: ScanoutId,
        _damage: &[ScanoutRect],
    ) -> Result<CommitId, DeviceError> {
        self.next_commit += 1;
        Ok(CommitId(self.next_commit))
    }

    fn set_power(&mut self, _output: OutputId, _power: PanelPower) -> Result<(), DeviceError> {
        Err(DeviceError::Unsupported)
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

struct FuzzInput {
    info: InputDeviceInfo,
    records: VecDeque<InputRecord>,
    events: VecDeque<InputEvent>,
    pressed: Vec<HidUsage>,
}

impl FuzzInput {
    #[allow(clippy::unwrap_used, reason = "1 is a valid non-zero DeviceEpoch")]
    fn new() -> Self {
        Self {
            info: InputDeviceInfo {
                epoch: DeviceEpoch::new(1).unwrap(),
                kind: InputKind::Keyboard,
                layout: LayoutHint(0),
                reserved_keys: vec![ReservedKeyEntry {
                    usage: DEFAULT_STOP_KEY,
                    kind: ReservedKind::Stop,
                }],
            },
            records: VecDeque::new(),
            events: VecDeque::new(),
            pressed: Vec::new(),
        }
    }
}

impl InputDevice for FuzzInput {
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

    fn query_state(&self, out: &mut Vec<HidUsage>) -> Result<(), DeviceError> {
        out.extend_from_slice(&self.pressed);
        Ok(())
    }

    fn take_events(&mut self, out: &mut Vec<InputEvent>) -> usize {
        let mut n = 0;
        while let Some(e) = self.events.pop_front() {
            out.push(e);
            n += 1;
        }
        n
    }
}

#[derive(Default)]
struct FuzzConn {
    calls: VecDeque<(Vec<u8>, Option<FuzzMem>)>,
    queued: VecDeque<Vec<u8>>,
    events: VecDeque<Vec<u8>>,
    events_taken: u64,
    closed: bool,
}

#[derive(Default)]
struct FuzzTransport {
    accepts: VecDeque<Accepted>,
    ended: VecDeque<ConnId>,
    conns: BTreeMap<ConnId, FuzzConn>,
    next_conn: u64,
    created_mems: usize,
    dropped_mems: usize,
}

impl FuzzTransport {
    fn connect(&mut self, peer: PeerId) -> ConnId {
        self.next_conn += 1;
        let conn = ConnId(self.next_conn);
        self.conns.insert(conn, FuzzConn::default());
        self.accepts.push_back(Accepted { conn, peer });
        conn
    }

    fn drain_events(&mut self, conn: ConnId) {
        if let Some(c) = self.conns.get_mut(&conn) {
            c.events_taken = c.events_taken.saturating_add(c.events.len() as u64);
            c.events.clear();
        }
    }
}

impl SessionTransport for FuzzTransport {
    type Memory = FuzzMem;

    fn accept(&mut self) -> Option<Accepted> {
        self.accepts.pop_front()
    }

    fn take_call(&mut self, conn: ConnId, out: &mut [u8]) -> Option<Call<Self::Memory>> {
        let c = self.conns.get_mut(&conn)?;
        let (frame, mem) = c.calls.pop_front()?;
        if mem.is_some() {
            self.created_mems += 1;
        }
        let len = frame.len().min(out.len());
        out[..len].copy_from_slice(&frame[..len]);
        Some(Call { len, memory: mem })
    }

    fn take_queued(&mut self, conn: ConnId, out: &mut [u8]) -> Option<usize> {
        let c = self.conns.get_mut(&conn)?;
        let frame = c.queued.pop_front()?;
        let len = frame.len().min(out.len());
        out[..len].copy_from_slice(&frame[..len]);
        Some(len)
    }

    fn reply(&mut self, _conn: ConnId, _frame: &[u8]) -> Result<(), TransportError> {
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
        Ok(())
    }

    fn events_taken(&self, conn: ConnId) -> u64 {
        self.conns.get(&conn).map_or(0, |c| c.events_taken)
    }

    fn close(&mut self, conn: ConnId) {
        if let Some(c) = self.conns.get_mut(&conn) {
            c.closed = true;
            c.calls.clear();
            c.queued.clear();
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
        let row_bytes = src
            .width
            .checked_mul(src.bytes_per_pixel)
            .ok_or(CopyFault::OutOfBounds)? as usize;
        let x_bytes = src
            .x
            .checked_mul(src.bytes_per_pixel)
            .ok_or(CopyFault::OutOfBounds)? as usize;
        for r in 0..src.height {
            let s_off = (src.offset as usize)
                .checked_add((src.y + r) as usize * src.stride as usize + x_bytes)
                .ok_or(CopyFault::OutOfBounds)?;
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
struct FuzzStopPort {
    next_id: u64,
}

impl StopPort for FuzzStopPort {
    fn request(&mut self, _req: StopRequest) -> Result<StopId, StopError> {
        self.next_id += 1;
        Ok(StopId(self.next_id))
    }

    fn take_reports(&mut self, _out: &mut Vec<StopReport>) -> usize {
        0
    }
}

struct FuzzHost {
    now: MonoTime,
    displays: Vec<FuzzDisplay>,
    inputs: Vec<FuzzInput>,
    transport: FuzzTransport,
    stop_port: FuzzStopPort,
}

impl FuzzHost {
    fn new() -> Self {
        Self {
            now: MonoTime::ZERO,
            displays: vec![FuzzDisplay::new()],
            inputs: vec![FuzzInput::new()],
            transport: FuzzTransport::default(),
            stop_port: FuzzStopPort::default(),
        }
    }
}

impl ServerHost for FuzzHost {
    type Display = FuzzDisplay;
    type Input = FuzzInput;
    type Transport = FuzzTransport;
    type Stop = FuzzStopPort;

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

struct FuzzPolicy;

impl WindowPolicy for FuzzPolicy {
    fn handle(&mut self, event: PolicyEvent, out: &mut Vec<PolicyDecision>) {
        if let PolicyEvent::ViewCreated { session, view, .. } = event {
            out.push(PolicyDecision::Place {
                view,
                output: PolicyOutputId(0),
                layer: PolicyLayer::Application,
                rect: PolicyRect::new(0, 0, 32, 32),
            });
            out.push(PolicyDecision::SetFocus { view: Some(view) });
            out.push(PolicyDecision::SetForeground {
                session: Some(session),
            });
        }
    }
}

#[allow(clippy::unwrap_used, reason = "invariant helper checks open session")]
fn check_invariants(srv: &ServerLoop<FuzzPolicy, FuzzMem>, prev_gen: &mut FocusGen) {
    let core = srv.core();
    let cur_gen = core.focus_generation();
    assert!(cur_gen >= *prev_gen, "FocusGen decreased");
    *prev_gen = cur_gen;
    if cur_gen == FocusGen::new(u64::MAX) {
        assert!(core.focus_holder().is_none());
    }
    assert!(core.focus().pressed_keys().count() <= MAX_PRESSED);
    for sid in core.open_session_ids() {
        let sess = core.session(sid).unwrap();
        let quotas = sess.quotas();
        assert!(core.session_view_count(sid) <= quotas.max_views as usize);
        assert!(core.used_view_count(sid) <= quotas.max_views);
        assert!(core.used_buffer_count(sid) <= quotas.max_buffers);
        assert!(core.used_buffer_bytes(sid) <= quotas.max_buffer_bytes);
    }
}

#[allow(clippy::unwrap_used, reason = "test helper encoding valid Request")]
fn encode_req(object: ObjectId, req: Request) -> Vec<u8> {
    let mut buf = [0u8; MAX_FRAME];
    let len = encode_message(object, &Message::Request(req), &mut buf).unwrap();
    buf[..len].to_vec()
}

#[allow(
    clippy::unwrap_used,
    reason = "test helper constructing non-zero ObjectId"
)]
fn oid(raw: u32) -> ObjectId {
    ObjectId::new(raw).unwrap()
}

#[test]
fn fz01_random_inbound_10_000() {
    let mut host = FuzzHost::new();
    let cfg = ServerLoopConfig::default();
    let quotas = cfg.base_config.quotas;
    let pt = PolicyTable::new(quotas).with_peer(PeerId(1), SessionRole::APPLICATION, None);
    let mut srv = ServerLoop::new(cfg, pt, FuzzPolicy, &mut host).unwrap();

    let mut rng = Xorshift64(0x9E37_79B9_7F4A_7C15);
    let mut prev_gen = FocusGen::new(0);
    let mut active_conns: Vec<ConnId> = Vec::new();

    for step in 0..FUZZ_INBOUND_RANDOM {
        host.now = host
            .now
            .saturating_add_nanos((rng.next_u64() % 5_000_000) + 1);
        match rng.range(5) {
            0 => {
                // Random InputRecord
                let body = match rng.range(4) {
                    0 | 1 => RecordBody::Key {
                        usage: HidUsage::new(0x07, (rng.next_u32() % 256) as u16),
                        state: if rng.next_u32().is_multiple_of(2) {
                            KeyState::Press
                        } else {
                            KeyState::Release
                        },
                    },
                    2 => RecordBody::PacketEnd,
                    _ => {
                        host.inputs[0].pressed.clear();
                        let count = rng.range(40);
                        for _ in 0..count {
                            host.inputs[0]
                                .pressed
                                .push(HidUsage::new(0x07, (rng.next_u32() % 256) as u16));
                        }
                        RecordBody::Dropped
                    }
                };
                host.inputs[0].records.push_back(InputRecord {
                    time: host.now,
                    body,
                });
            }
            1 => {
                // Random DisplayEvent (including invalid/stale commits & epochs)
                let ev = match rng.range(5) {
                    0 => DisplayEvent::completed(CommitId(rng.next_u64()), host.now),
                    1 => DisplayEvent::vblank(OutputId(rng.next_u32() % 4), host.now),
                    2 => DisplayEvent::released(ScanoutId(rng.next_u64())),
                    3 => DisplayEvent::holder_lost(),
                    _ => {
                        let ep = DeviceEpoch::new((rng.next_u64() % 4) + 1).unwrap();
                        host.displays[0].epoch = ep;
                        DisplayEvent::epoch_changed(ep)
                    }
                };
                host.displays[0].events.push_back(ev);
            }
            2 => {
                // Random InputEvent
                let ev = if rng.next_u32().is_multiple_of(4) {
                    InputEvent::removed()
                } else {
                    let ep = DeviceEpoch::new((rng.next_u64() % 4) + 1).unwrap();
                    InputEvent::epoch_changed(ep)
                };
                host.inputs[0].events.push_back(ev);
            }
            3 | 4 => {
                // Random inbound wire bytes / connections
                if active_conns.is_empty() || (active_conns.len() < 4 && rng.range(8) == 0) {
                    let c = host.transport.connect(PeerId(1));
                    active_conns.push(c);
                }
                let idx = rng.range(active_conns.len());
                let conn = active_conns[idx];
                let len = (rng.next_u32() as usize % MAX_FRAME).max(1);
                let mut bytes = vec![0u8; len];
                for b in &mut bytes {
                    *b = rng.next_u32() as u8;
                }
                if let Some(c) = host.transport.conns.get_mut(&conn) {
                    if rng.next_u32().is_multiple_of(3) {
                        let mem = if rng.next_u32().is_multiple_of(2) {
                            Some(FuzzMem {
                                bytes: vec![0xAA; 64],
                            })
                        } else {
                            None
                        };
                        c.calls.push_back((bytes, mem));
                    } else {
                        c.queued.push_back(bytes);
                    }
                }
            }
            _ => {}
        }

        if step % 10 == 9 {
            srv.step_round(&mut host);
            for &c in &active_conns {
                host.transport.drain_events(c);
            }
            active_conns.retain(|c| !host.transport.conns.get(c).is_none_or(|st| st.closed));
            check_invariants(&srv, &mut prev_gen);
        }
    }

    // Drain remaining work & disconnect all open connections, asserting 0 leaked memories!
    for &c in &active_conns {
        host.transport.ended.push_back(c);
    }
    srv.run_until_idle(&mut host, 64);
    check_invariants(&srv, &mut prev_gen);
    assert_eq!(srv.buffer_memory_count(), 0);
    assert_eq!(host.transport.dropped_mems, host.transport.created_mems);
}

#[test]
fn fz02_mutated_inbound_1_000() {
    let mut host = FuzzHost::new();
    let cfg = ServerLoopConfig::default();
    let pt = PolicyTable::new(cfg.base_config.quotas).with_peer(
        PeerId(1),
        SessionRole::APPLICATION,
        None,
    );
    let mut srv = ServerLoop::new(cfg, pt, FuzzPolicy, &mut host).unwrap();

    let mut rng = Xorshift64(0xD1B5_4A32_D192_ED03);
    let mut prev_gen = FocusGen::new(0);

    let mut dmg = DamageRectList::new();
    dmg.push(RawDamageRect {
        x: 0,
        y: 0,
        width: 16,
        height: 16,
    })
    .unwrap();

    let seed_frames: Vec<(ObjectId, Request, bool)> = vec![
        (
            ObjectId::SESSION,
            Request::Hello {
                queued_before: 0,
                major: PROTOCOL_MAJOR,
                session_version: 1,
            },
            false,
        ),
        (
            ObjectId::SESSION,
            Request::Bind {
                queued_before: 0,
                interface: InterfaceId::Seat.number(),
                new_id: oid(2),
                version: 1,
            },
            false,
        ),
        (
            oid(2),
            Request::SeatGetKeyboard {
                queued_before: 0,
                new_id: oid(3),
                version: 1,
            },
            false,
        ),
        (
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 0,
                new_id: oid(4),
                version: 1,
            },
            false,
        ),
        (
            ObjectId::SESSION,
            Request::CreateAppView {
                queued_before: 0,
                new_id: oid(5),
                version: 1,
                surface: oid(4),
            },
            false,
        ),
        (
            ObjectId::SESSION,
            Request::CreateBuffer {
                queued_before: 0,
                new_id: oid(6),
                version: 1,
                width: 32,
                height: 32,
                stride: 128,
                format: PixelFormat::Rgba8Premul,
            },
            true,
        ),
        (
            oid(4),
            Request::SurfaceCommit {
                seq: 1,
                buffer: oid(6),
                damage: dmg,
            },
            false,
        ),
        (oid(6), Request::BufferDestroy, false),
        (oid(5), Request::AppViewDestroy, false),
        (oid(4), Request::SurfaceDestroy, false),
    ];

    let mut conn = host.transport.connect(PeerId(1));

    for i in 0..FUZZ_INBOUND_MUTATED {
        if host.transport.conns.get(&conn).is_none_or(|c| c.closed) {
            conn = host.transport.connect(PeerId(1));
        }

        // Valid or mutated device/input events
        match rng.range(4) {
            0 => {
                let u = if rng.next_u32().is_multiple_of(5) {
                    DEFAULT_STOP_KEY
                } else {
                    HidUsage::new(0x07, (0x04 + (rng.next_u32() % 40)) as u16)
                };
                host.inputs[0].records.push_back(InputRecord {
                    time: host.now,
                    body: RecordBody::Key {
                        usage: u,
                        state: if rng.next_u32().is_multiple_of(2) {
                            KeyState::Press
                        } else {
                            KeyState::Release
                        },
                    },
                });
                if rng.next_u32().is_multiple_of(2) {
                    host.inputs[0].records.push_back(InputRecord {
                        time: host.now,
                        body: RecordBody::PacketEnd,
                    });
                }
            }
            1 => {
                let ep = DeviceEpoch::new((rng.next_u64() % 3) + 1).unwrap();
                host.displays[0].epoch = ep;
                host.displays[0]
                    .events
                    .push_back(DisplayEvent::epoch_changed(ep));
            }
            _ => {}
        }

        // Pick a valid frame and randomly keep valid or mutate 1..=2 bytes
        let (obj, req, needs_mem) = seed_frames[i % seed_frames.len()];
        let mut frame = encode_req(obj, req);
        if rng.range(3) == 0 && !frame.is_empty() {
            let pos = rng.range(frame.len());
            frame[pos] ^= (rng.next_u32() as u8).max(1);
        }
        let mem = if needs_mem && rng.range(4) != 0 {
            Some(FuzzMem {
                bytes: vec![0x77; 32 * 32 * 4],
            })
        } else {
            None
        };
        if let Some(c) = host.transport.conns.get_mut(&conn) {
            if req.is_call() {
                c.calls.push_back((frame, mem));
            } else {
                c.queued.push_back(frame);
            }
        }

        host.now = host.now.saturating_add_nanos(1_000_000);
        srv.step_round(&mut host);
        host.transport.drain_events(conn);
        check_invariants(&srv, &mut prev_gen);
    }

    host.transport.ended.push_back(conn);
    srv.run_until_idle(&mut host, 64);
    check_invariants(&srv, &mut prev_gen);
    assert_eq!(srv.buffer_memory_count(), 0);
    assert_eq!(host.transport.dropped_mems, host.transport.created_mems);
}
