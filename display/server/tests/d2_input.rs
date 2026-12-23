//! D2 input pipeline, keymap, layers, timing, multi-instance, resync, stop-key,
//! focus-change repeat cancellation, and device timestamp tests. A key event keeps
//! the time of its input record, not the time at which the server reads it.

use std::collections::{BTreeMap, VecDeque};

use kosmo_focus::{ReservedKey, ReservedKind};
use kosmo_proto::{
    Direction, Event, InterfaceId, MAX_FRAME, Message, ObjectId, PROTOCOL_MAJOR, Request,
    ServerConfig, SessionRole, decode_with_interface, encode_message,
};
use kosmo_server::{
    Accepted, Call, CommitId, ConnId, CopyFault, CopySource, DEFAULT_LONG_PRESS_THRESHOLD_NS,
    DEFAULT_REPEAT_DELAY_NS, DEFAULT_REPEAT_INTERVAL_NS, DEFAULT_STOP_KEY, DeviceEpoch,
    DeviceError, DisplayCapabilities, DisplayDevice, DisplayEvent, DisplayInfo, DisplayMode,
    HostPartsMut, InputDevice, InputDeviceInfo, InputEvent, InputKind, InputPipeline,
    InputSettings, KeyEntry, Keymap, KeymapError, LayerKey, LayerKeyDef, LayerMask, LayerMode,
    LayoutHint, MAX_PRESSED, OutputId, OutputInfo, PanelPower, PeerId, PipelineAction,
    PixelFormatSet, PolicyDecision, PolicyEvent, PolicyGlobalKey, PolicyLayer, PolicyRect,
    PolicyTable, ReservedKeyEntry, Scanout, ScanoutId, ScanoutRect, ServerHost, ServerLoop,
    ServerLoopConfig, ServerWaitEnd, SessionTransport, StopError, StopId, StopPort, StopReport,
    StopRequest, StopScope, TimingKind, TransformSet, TransportError, WindowPolicy, host_us_keymap,
};
use kosmo_types::{
    Epoch, HidUsage, InputRecord, KeyAction, KeyEvent, KeyMeaning, KeyState, ModSet, MonoTime,
    NamedKey, PixelFormat, RecordBody,
};

fn usage(id: u16) -> HidUsage {
    HidUsage::new(0x07, id)
}

fn rec_key(t_ns: u64, u: HidUsage, state: KeyState) -> InputRecord {
    InputRecord {
        time: MonoTime::from_nanos(t_ns),
        body: RecordBody::Key { usage: u, state },
    }
}

fn rec_end(t_ns: u64) -> InputRecord {
    InputRecord {
        time: MonoTime::from_nanos(t_ns),
        body: RecordBody::PacketEnd,
    }
}

fn rec_dropped(t_ns: u64) -> InputRecord {
    InputRecord {
        time: MonoTime::from_nanos(t_ns),
        body: RecordBody::Dropped,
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
struct TestInput {
    info: InputDeviceInfo,
    records: VecDeque<InputRecord>,
    events: VecDeque<InputEvent>,
    pressed: Vec<HidUsage>,
}

impl TestInput {
    #[allow(clippy::unwrap_used, reason = "1 is a valid non-zero DeviceEpoch")]
    fn new_keyboard(reserved_keys: Vec<ReservedKeyEntry>) -> Self {
        Self {
            info: InputDeviceInfo {
                epoch: DeviceEpoch::new(1).unwrap(),
                kind: InputKind::Keyboard,
                layout: LayoutHint(0),
                reserved_keys,
            },
            records: VecDeque::new(),
            events: VecDeque::new(),
            pressed: Vec::new(),
        }
    }

    #[allow(clippy::unwrap_used, reason = "1 is a valid non-zero DeviceEpoch")]
    fn new_buttons(reserved_keys: Vec<ReservedKeyEntry>) -> Self {
        Self {
            info: InputDeviceInfo {
                epoch: DeviceEpoch::new(1).unwrap(),
                kind: InputKind::Buttons,
                layout: LayoutHint(0),
                reserved_keys,
            },
            records: VecDeque::new(),
            events: VecDeque::new(),
            pressed: Vec::new(),
        }
    }
}

impl InputDevice for TestInput {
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

struct TestDisplay {
    info: DisplayInfo,
    next_id: u64,
}

impl TestDisplay {
    #[allow(clippy::unwrap_used, reason = "1 is a valid non-zero DeviceEpoch")]
    fn new() -> Self {
        Self {
            info: DisplayInfo {
                epoch: DeviceEpoch::new(1).unwrap(),
                capabilities: DisplayCapabilities {
                    vblank: true,
                    released: true,
                    max_scanouts: 2,
                    panel_power: false,
                },
                outputs: vec![OutputInfo {
                    id: OutputId(0),
                    mode: DisplayMode {
                        width: 64,
                        height: 48,
                        refresh_mhz: 60_000,
                    },
                    formats: PixelFormatSet::from_format(PixelFormat::Rgba8Premul),
                    transforms: TransformSet::IDENTITY,
                }],
            },
            next_id: 1,
        }
    }
}

impl DisplayDevice for TestDisplay {
    fn info(&self) -> DisplayInfo {
        self.info.clone()
    }

    fn alloc_scanout(
        &mut self,
        output: OutputId,
        format: PixelFormat,
    ) -> Result<Scanout, DeviceError> {
        let id = ScanoutId(self.next_id);
        self.next_id += 1;
        Ok(Scanout {
            id,
            output,
            epoch: self.info.epoch,
            width: 64,
            height: 48,
            stride: 64 * format.bytes_per_pixel(),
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
        Ok(CommitId(1))
    }

    fn set_power(&mut self, _output: OutputId, _power: PanelPower) -> Result<(), DeviceError> {
        Err(DeviceError::Unsupported)
    }

    fn take_events(&mut self, _out: &mut Vec<DisplayEvent>) -> usize {
        0
    }
}

#[derive(Default)]
struct TestConn {
    calls: VecDeque<Call<Vec<u8>>>,
    call_frames: VecDeque<Vec<u8>>,
    queued: VecDeque<Vec<u8>>,
    replies: VecDeque<Vec<u8>>,
    events: VecDeque<Vec<u8>>,
    events_taken: u64,
    closed: bool,
}

#[derive(Default)]
struct TestTransport {
    accepts: VecDeque<Accepted>,
    ended: VecDeque<ConnId>,
    conns: BTreeMap<ConnId, TestConn>,
    next_conn: u64,
    dropped_memories: usize,
}

impl TestTransport {
    fn connect(&mut self, peer: PeerId) -> ConnId {
        self.next_conn += 1;
        let conn = ConnId(self.next_conn);
        self.conns.insert(conn, TestConn::default());
        self.accepts.push_back(Accepted { conn, peer });
        conn
    }

    #[allow(
        clippy::unwrap_used,
        reason = "test helper pushing call onto known conn"
    )]
    fn push_call(&mut self, conn: ConnId, frame: Vec<u8>) {
        let c = self.conns.get_mut(&conn).unwrap();
        c.calls.push_back(Call {
            len: frame.len(),
            memory: None,
        });
        c.call_frames.push_back(frame);
    }

    fn pop_event(&mut self, conn: ConnId) -> Option<Vec<u8>> {
        let c = self.conns.get_mut(&conn)?;
        let ev = c.events.pop_front()?;
        c.events_taken += 1;
        Some(ev)
    }
}

impl SessionTransport for TestTransport {
    type Memory = Vec<u8>;

    fn accept(&mut self) -> Option<Accepted> {
        self.accepts.pop_front()
    }

    fn take_call(&mut self, conn: ConnId, out: &mut [u8]) -> Option<Call<Self::Memory>> {
        let c = self.conns.get_mut(&conn)?;
        let call = c.calls.pop_front()?;
        let frame = c.call_frames.pop_front()?;
        out[..frame.len()].copy_from_slice(&frame);
        Some(call)
    }

    fn take_queued(&mut self, conn: ConnId, out: &mut [u8]) -> Option<usize> {
        let c = self.conns.get_mut(&conn)?;
        let frame = c.queued.pop_front()?;
        out[..frame.len()].copy_from_slice(&frame);
        Some(frame.len())
    }

    fn reply(&mut self, conn: ConnId, frame: &[u8]) -> Result<(), TransportError> {
        let c = self
            .conns
            .get_mut(&conn)
            .ok_or(TransportError::UnknownConn)?;
        c.replies.push_back(frame.to_vec());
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
        }
    }

    fn ended(&mut self) -> Option<ConnId> {
        self.ended.pop_front()
    }

    fn copy_rows(
        &self,
        _mem: &Self::Memory,
        _src: CopySource,
        _dst: &mut [u8],
        _dst_stride: u32,
    ) -> Result<(), CopyFault> {
        Ok(())
    }

    fn drop_memory(&mut self, _mem: Self::Memory) {
        self.dropped_memories += 1;
    }
}

#[derive(Default)]
struct TestStopPort {
    requests: Vec<StopRequest>,
    next_id: u64,
}

impl StopPort for TestStopPort {
    fn request(&mut self, req: StopRequest) -> Result<StopId, StopError> {
        self.next_id += 1;
        self.requests.push(req);
        Ok(StopId(self.next_id))
    }

    fn take_reports(&mut self, _out: &mut Vec<StopReport>) -> usize {
        0
    }
}

struct TestHost {
    now: MonoTime,
    displays: Vec<TestDisplay>,
    inputs: Vec<TestInput>,
    transport: TestTransport,
    stop_port: TestStopPort,
}

impl TestHost {
    fn new(inputs: Vec<TestInput>) -> Self {
        Self {
            now: MonoTime::ZERO,
            displays: vec![TestDisplay::new()],
            inputs,
            transport: TestTransport::default(),
            stop_port: TestStopPort::default(),
        }
    }
}

impl ServerHost for TestHost {
    type Display = TestDisplay;
    type Input = TestInput;
    type Transport = TestTransport;
    type Stop = TestStopPort;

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

#[derive(Default)]
struct FocusLastPolicy {
    views: Vec<kosmo_server::PolicyViewId>,
    last_sess: Option<kosmo_server::PolicySessionId>,
    global_keys: Vec<(HidUsage, PolicyGlobalKey, MonoTime)>,
}

impl WindowPolicy for FocusLastPolicy {
    fn handle(&mut self, event: PolicyEvent, out: &mut Vec<PolicyDecision>) {
        match event {
            PolicyEvent::ViewCreated { session, view, .. } => {
                self.views.push(view);
                self.last_sess = Some(session);
                out.push(PolicyDecision::Place {
                    view,
                    output: kosmo_server::PolicyOutputId(0),
                    layer: PolicyLayer::Application,
                    rect: PolicyRect::new(0, 0, 64, 48),
                });
                out.push(PolicyDecision::SetFocus { view: Some(view) });
                out.push(PolicyDecision::SetForeground {
                    session: Some(session),
                });
            }
            PolicyEvent::GlobalKey { usage, kind, time } => {
                self.global_keys.push((usage, kind, time));
                if let Some(&v) = self.views.first() {
                    out.push(PolicyDecision::SetFocus { view: Some(v) });
                }
            }
            _ => {}
        }
    }
}

#[allow(clippy::unwrap_used, reason = "valid static test keymap")]
fn layer_test_keymap() -> Keymap {
    let shift_key = usage(0xF0);
    let alpha_key = usage(0xF1);
    let fn_key = usage(0xF2);
    let key_a = usage(0x04);
    let key_lp = usage(0x05);

    let layer_keys = vec![
        LayerKeyDef {
            usage: shift_key,
            layer: LayerKey::Shift,
        },
        LayerKeyDef {
            usage: alpha_key,
            layer: LayerKey::Alpha,
        },
        LayerKeyDef {
            usage: fn_key,
            layer: LayerKey::Fn,
        },
    ];

    let mut entries = Vec::new();
    let combos = [
        (LayerMask::EMPTY, 'a'),
        (LayerMask::SHIFT, 'S'),
        (LayerMask::ALPHA, 'A'),
        (LayerMask::FN, 'f'),
        (LayerMask::SHIFT.with(LayerMask::ALPHA), 'X'),
        (LayerMask::SHIFT.with(LayerMask::FN), 'F'),
        (LayerMask::ALPHA.with(LayerMask::FN), 'g'),
        (
            LayerMask::SHIFT.with(LayerMask::ALPHA).with(LayerMask::FN),
            'Z',
        ),
    ];
    for (layers, ch) in combos {
        entries.push(KeyEntry {
            usage: key_a,
            layers,
            pc_shift: false,
            meaning: Some(KeyMeaning::Char(ch)),
            timing: TimingKind::Repeat,
        });
        entries.push(KeyEntry {
            usage: key_a,
            layers,
            pc_shift: true,
            meaning: None,
            timing: TimingKind::None,
        });
        for pc_shift in [false, true] {
            let (meaning, timing) =
                if !pc_shift && (layers == LayerMask::EMPTY || layers == LayerMask::FN) {
                    (Some(KeyMeaning::Char('L')), TimingKind::LongPress)
                } else {
                    (None, TimingKind::None)
                };
            entries.push(KeyEntry {
                usage: key_lp,
                layers,
                pc_shift,
                meaning,
                timing,
            });
        }
    }

    Keymap::new(layer_keys, entries, true).unwrap()
}

fn key_events(actions: &[PipelineAction]) -> Vec<KeyEvent> {
    actions
        .iter()
        .filter_map(|a| match *a {
            PipelineAction::KeyEvent { event: ev, .. } => Some(ev),
            PipelineAction::ReservedRecord { .. } => None,
        })
        .collect()
}

#[test]
fn i01_host_us_shift_then_6_latches_caret_across_early_shift_release() {
    let dev = TestInput::new_keyboard(vec![]);
    let mut pipe = InputPipeline::new(
        host_us_keymap(),
        InputSettings::default(),
        &[],
        &[dev.info()],
    )
    .unwrap();
    let mut inputs = [dev];
    let mut out = Vec::new();

    // Press LShift (0xE1), press '6' (0x23), release LShift, release '6'
    inputs[0].records.extend([
        rec_key(10, usage(0xE1), KeyState::Press),
        rec_end(10),
        rec_key(20, usage(0x23), KeyState::Press),
        rec_end(20),
        rec_key(30, usage(0xE1), KeyState::Release),
        rec_end(30),
        rec_key(40, usage(0x23), KeyState::Release),
        rec_end(40),
    ]);

    pipe.poll_devices(&mut inputs, MonoTime::from_nanos(50), &mut out);
    let evs = key_events(&out);
    assert_eq!(evs.len(), 4);

    assert_eq!(evs[0].usage, usage(0xE1));
    assert_eq!(evs[0].meaning, KeyMeaning::Named(NamedKey::MOD_SHIFT));
    assert_eq!(evs[0].action, KeyAction::Press);
    assert_eq!(evs[0].mods.hid_modifiers(), 0x02);

    assert_eq!(evs[1].usage, usage(0x23));
    assert_eq!(evs[1].meaning, KeyMeaning::Char('^'));
    assert_eq!(evs[1].action, KeyAction::Press);
    assert_eq!(evs[1].mods.hid_modifiers(), 0x02);

    assert_eq!(evs[2].usage, usage(0xE1));
    assert_eq!(evs[2].action, KeyAction::Release);
    assert_eq!(evs[2].mods.hid_modifiers(), 0x00);

    // Physical HidUsage(0x07, 0x23) preserved and meaning remains '^' after Shift release!
    assert_eq!(evs[3].usage, usage(0x23));
    assert_eq!(evs[3].meaning, KeyMeaning::Char('^'));
    assert_eq!(evs[3].action, KeyAction::Release);
    assert_eq!(evs[3].mods.hid_modifiers(), 0x00);
}

#[test]
fn i02_host_us_named_keys_all_pc_modifiers_and_unmapped_ignored() {
    let dev = TestInput::new_keyboard(vec![]);
    let mut pipe = InputPipeline::new(
        host_us_keymap(),
        InputSettings::default(),
        &[],
        &[dev.info()],
    )
    .unwrap();
    let mut inputs = [dev];
    let mut out = Vec::new();

    // Named keys (Left/Right/Delete repeat; Execute/Cancel have TimingKind::None)
    for (id, expected) in [
        (0x50, NamedKey::LEFT),
        (0x4F, NamedKey::RIGHT),
        (0x2A, NamedKey::DELETE),
    ] {
        inputs[0].records.extend([
            rec_key(10, usage(id), KeyState::Press),
            rec_end(10),
            rec_key(20, usage(id), KeyState::Release),
            rec_end(20),
        ]);
        out.clear();
        pipe.poll_devices(&mut inputs, MonoTime::from_nanos(25), &mut out);
        let evs = key_events(&out);
        assert_eq!(evs.len(), 2);
        assert_eq!(evs[0].meaning, KeyMeaning::Named(expected));
        assert_eq!(evs[1].meaning, KeyMeaning::Named(expected));
    }

    for (id, expected) in [
        (0x28, NamedKey::EXECUTE),
        (0x58, NamedKey::EXECUTE),
        (0x29, NamedKey::CANCEL),
    ] {
        inputs[0]
            .records
            .extend([rec_key(30, usage(id), KeyState::Press), rec_end(30)]);
        out.clear();
        pipe.poll_devices(&mut inputs, MonoTime::from_nanos(30), &mut out);
        let evs = key_events(&out);
        assert_eq!(evs.len(), 1);
        assert_eq!(evs[0].meaning, KeyMeaning::Named(expected));
        assert_eq!(evs[0].action, KeyAction::Press);

        // Hold past DEFAULT_REPEAT_DELAY_NS and long-press threshold: 0 Repeat events
        out.clear();
        pipe.tick_timers(
            MonoTime::from_nanos(30 + DEFAULT_REPEAT_DELAY_NS + DEFAULT_REPEAT_INTERVAL_NS * 4),
            &mut out,
        );
        assert!(out.is_empty());

        inputs[0]
            .records
            .extend([rec_key(90, usage(id), KeyState::Release), rec_end(90)]);
        out.clear();
        pipe.poll_devices(&mut inputs, MonoTime::from_nanos(90), &mut out);
        let evs = key_events(&out);
        assert_eq!(evs.len(), 1);
        assert_eq!(evs[0].meaning, KeyMeaning::Named(expected));
        assert_eq!(evs[0].action, KeyAction::Release);
    }

    // All 8 PC modifiers 0xE0..=0xE7: check low 8 bits and zero repeat/long-press
    let expected_mods = [
        (0xE0_u16, NamedKey::MOD_CTRL),
        (0xE1, NamedKey::MOD_SHIFT),
        (0xE2, NamedKey::MOD_ALT),
        (0xE3, NamedKey::MOD_GUI),
        (0xE4, NamedKey::MOD_CTRL),
        (0xE5, NamedKey::MOD_SHIFT),
        (0xE6, NamedKey::MOD_ALT),
        (0xE7, NamedKey::MOD_GUI),
    ];
    for (bit, (id, named)) in expected_mods.into_iter().enumerate() {
        inputs[0]
            .records
            .extend([rec_key(100, usage(id), KeyState::Press), rec_end(100)]);
        out.clear();
        pipe.poll_devices(&mut inputs, MonoTime::from_nanos(100), &mut out);
        let evs = key_events(&out);
        assert_eq!(evs.len(), 1);
        assert_eq!(evs[0].meaning, KeyMeaning::Named(named));
        assert_eq!(evs[0].mods.hid_modifiers(), 1_u8 << bit);

        // No repeat or long press even after 2s
        out.clear();
        pipe.tick_timers(MonoTime::from_nanos(2_500_000_000), &mut out);
        assert!(out.is_empty());

        inputs[0]
            .records
            .extend([rec_key(200, usage(id), KeyState::Release), rec_end(200)]);
        out.clear();
        pipe.poll_devices(&mut inputs, MonoTime::from_nanos(200), &mut out);
        let evs = key_events(&out);
        assert_eq!(evs.len(), 1);
        assert_eq!(evs[0].action, KeyAction::Release);
        assert_eq!(evs[0].mods.hid_modifiers(), 0);
    }

    // Unmapped keys (Tab 0x2B, Home 0x4A, F1 0x3A) emit nothing
    for unmapped in [0x2B_u16, 0x4A, 0x3A] {
        inputs[0].records.extend([
            rec_key(300, usage(unmapped), KeyState::Press),
            rec_end(300),
            rec_key(310, usage(unmapped), KeyState::Release),
            rec_end(310),
        ]);
    }
    out.clear();
    pipe.poll_devices(&mut inputs, MonoTime::from_nanos(320), &mut out);
    assert!(out.is_empty());
}

#[test]
fn i03_shift_and_alpha_latch_lock_three_state_machine() {
    let dev = TestInput::new_keyboard(vec![]);
    let mut pipe = InputPipeline::new(
        layer_test_keymap(),
        InputSettings::default(),
        &[],
        &[dev.info()],
    )
    .unwrap();
    let mut inputs = [dev];
    let mut out = Vec::new();
    let shift = usage(0xF0);
    let alpha = usage(0xF1);
    let key_a = usage(0x04);

    // 1. Shift Off -> Latched; ModSet bits 8..=9 == 2
    inputs[0].records.extend([
        rec_key(1, shift, KeyState::Press),
        rec_end(1),
        rec_key(2, shift, KeyState::Release),
        rec_end(2),
    ]);
    pipe.poll_devices(&mut inputs, MonoTime::from_nanos(5), &mut out);
    assert!(out.is_empty());
    assert_eq!(
        (pipe.current_mods().bits() >> 8) & 0b11,
        LayerMode::Latched as u16
    );

    // Next normal key consumes Shift back to Off, and its ModSet snapshot has 0 in bits 8..=9!
    inputs[0].records.extend([
        rec_key(10, key_a, KeyState::Press),
        rec_end(10),
        rec_key(20, key_a, KeyState::Release),
        rec_end(20),
    ]);
    pipe.poll_devices(&mut inputs, MonoTime::from_nanos(25), &mut out);
    let evs = key_events(&out);
    assert_eq!(evs.len(), 2);
    assert_eq!(evs[0].meaning, KeyMeaning::Char('S'));
    assert_eq!(evs[0].mods.bits() & 0x0F00, 0);

    // 2. Shift Off -> Latched -> Locked; stays Locked across multiple normal keys, then -> Off
    out.clear();
    inputs[0].records.extend([
        rec_key(30, shift, KeyState::Press),
        rec_end(30),
        rec_key(31, shift, KeyState::Release),
        rec_end(31),
        rec_key(32, shift, KeyState::Press),
        rec_end(32),
        rec_key(33, shift, KeyState::Release),
        rec_end(33),
        rec_key(40, key_a, KeyState::Press),
        rec_end(40),
        rec_key(41, key_a, KeyState::Release),
        rec_end(41),
        rec_key(50, key_a, KeyState::Press),
        rec_end(50),
        rec_key(51, key_a, KeyState::Release),
        rec_end(51),
    ]);
    pipe.poll_devices(&mut inputs, MonoTime::from_nanos(60), &mut out);
    let evs = key_events(&out);
    assert_eq!(evs.len(), 4);
    assert_eq!(evs[0].meaning, KeyMeaning::Char('S'));
    assert_eq!((evs[0].mods.bits() >> 8) & 0b11, LayerMode::Locked as u16);
    assert_eq!(evs[2].meaning, KeyMeaning::Char('S'));
    assert_eq!((evs[2].mods.bits() >> 8) & 0b11, LayerMode::Locked as u16);

    // Press Shift again -> Off
    out.clear();
    inputs[0].records.extend([
        rec_key(60, shift, KeyState::Press),
        rec_end(60),
        rec_key(61, shift, KeyState::Release),
        rec_end(61),
    ]);
    pipe.poll_devices(&mut inputs, MonoTime::from_nanos(65), &mut out);
    assert_eq!(
        (pipe.current_mods().bits() >> 8) & 0b11,
        LayerMode::Off as u16
    );

    // 3. Alpha Off -> Latched; normal key consumes Latched Alpha with bits 10..=11 == 0
    inputs[0].records.extend([
        rec_key(70, alpha, KeyState::Press),
        rec_end(70),
        rec_key(71, alpha, KeyState::Release),
        rec_end(71),
    ]);
    pipe.poll_devices(&mut inputs, MonoTime::from_nanos(75), &mut out);
    assert_eq!(
        (pipe.current_mods().bits() >> 10) & 0b11,
        LayerMode::Latched as u16
    );

    out.clear();
    inputs[0].records.extend([
        rec_key(76, key_a, KeyState::Press),
        rec_end(76),
        rec_key(77, key_a, KeyState::Release),
        rec_end(77),
    ]);
    pipe.poll_devices(&mut inputs, MonoTime::from_nanos(78), &mut out);
    let evs = key_events(&out);
    assert_eq!(evs.len(), 2);
    assert_eq!(evs[0].meaning, KeyMeaning::Char('A'));
    assert_eq!((evs[0].mods.bits() >> 10) & 0b11, 0);
    assert_eq!((pipe.current_mods().bits() >> 10) & 0b11, 0);

    // Explicitly unmapped usage (`0x99`) while Shift is Latched emits 0 events and consumes latch
    out.clear();
    inputs[0].records.extend([
        rec_key(79, shift, KeyState::Press),
        rec_end(79),
        rec_key(80, shift, KeyState::Release),
        rec_end(80),
        rec_key(81, usage(0x99), KeyState::Press),
        rec_end(81),
        rec_key(82, usage(0x99), KeyState::Release),
        rec_end(82),
    ]);
    pipe.poll_devices(&mut inputs, MonoTime::from_nanos(83), &mut out);
    assert!(key_events(&out).is_empty());
    assert_eq!((pipe.current_mods().bits() >> 8) & 0b11, 0);

    // Explicit `meaning: None` entry (`key_lp` under Alpha) while Alpha is Latched emits 0 events and consumes latch
    out.clear();
    inputs[0].records.extend([
        rec_key(84, alpha, KeyState::Press),
        rec_end(84),
        rec_key(85, alpha, KeyState::Release),
        rec_end(85),
        rec_key(86, usage(0x05), KeyState::Press),
        rec_end(86),
        rec_key(87, usage(0x05), KeyState::Release),
        rec_end(87),
    ]);
    pipe.poll_devices(&mut inputs, MonoTime::from_nanos(88), &mut out);
    assert!(key_events(&out).is_empty());
    assert_eq!((pipe.current_mods().bits() >> 10) & 0b11, 0);

    // 4. Alpha Off -> Latched -> Locked -> Off (bits 10..=11)
    inputs[0].records.extend([
        rec_key(90, alpha, KeyState::Press),
        rec_end(90),
        rec_key(91, alpha, KeyState::Release),
        rec_end(91),
    ]);
    pipe.poll_devices(&mut inputs, MonoTime::from_nanos(92), &mut out);
    assert_eq!(
        (pipe.current_mods().bits() >> 10) & 0b11,
        LayerMode::Latched as u16
    );

    inputs[0].records.extend([
        rec_key(93, alpha, KeyState::Press),
        rec_end(93),
        rec_key(94, alpha, KeyState::Release),
        rec_end(94),
        rec_key(95, key_a, KeyState::Press),
        rec_end(95),
        rec_key(96, key_a, KeyState::Release),
        rec_end(96),
    ]);
    out.clear();
    pipe.poll_devices(&mut inputs, MonoTime::from_nanos(97), &mut out);
    let evs = key_events(&out);
    assert_eq!(evs[0].meaning, KeyMeaning::Char('A'));
    assert_eq!((evs[0].mods.bits() >> 10) & 0b11, LayerMode::Locked as u16);

    inputs[0].records.extend([
        rec_key(100, alpha, KeyState::Press),
        rec_end(100),
        rec_key(101, alpha, KeyState::Release),
        rec_end(101),
    ]);
    pipe.poll_devices(&mut inputs, MonoTime::from_nanos(105), &mut out);
    assert_eq!(
        (pipe.current_mods().bits() >> 10) & 0b11,
        LayerMode::Off as u16
    );
}

#[test]
fn i04_fn_held_layer_combines_with_latched_shift_without_consuming_fn() {
    let dev = TestInput::new_keyboard(vec![]);
    let mut pipe = InputPipeline::new(
        layer_test_keymap(),
        InputSettings::default(),
        &[],
        &[dev.info()],
    )
    .unwrap();
    let mut inputs = [dev];
    let mut out = Vec::new();
    let shift = usage(0xF0);
    let fn_key = usage(0xF2);
    let key_a = usage(0x04);

    // Latch Shift, then hold Fn, press 'a' twice, release Fn, press 'a' once
    inputs[0].records.extend([
        rec_key(10, shift, KeyState::Press),
        rec_end(10),
        rec_key(11, shift, KeyState::Release),
        rec_end(11),
        rec_key(20, fn_key, KeyState::Press),
        rec_end(20),
        rec_key(30, key_a, KeyState::Press),
        rec_end(30),
        rec_key(35, key_a, KeyState::Release),
        rec_end(35),
        rec_key(40, key_a, KeyState::Press),
        rec_end(40),
        rec_key(45, key_a, KeyState::Release),
        rec_end(45),
        rec_key(50, fn_key, KeyState::Release),
        rec_end(50),
        rec_key(60, key_a, KeyState::Press),
        rec_end(60),
        rec_key(65, key_a, KeyState::Release),
        rec_end(65),
    ]);

    pipe.poll_devices(&mut inputs, MonoTime::from_nanos(70), &mut out);
    let evs = key_events(&out);
    assert_eq!(evs.len(), 6);
    // First 'a': Fn + Latched Shift => 'F', Shift consumed (0), Fn remains Held (1)
    assert_eq!(evs[0].meaning, KeyMeaning::Char('F'));
    assert_eq!((evs[0].mods.bits() >> 8) & 0b11, LayerMode::Off as u16);
    assert_eq!((evs[0].mods.bits() >> 12) & 0b11, LayerMode::Held as u16);
    // Second 'a': Fn still Held => 'f'
    assert_eq!(evs[2].meaning, KeyMeaning::Char('f'));
    assert_eq!((evs[2].mods.bits() >> 12) & 0b11, LayerMode::Held as u16);
    // Third 'a': after Fn released => 'a', Fn = Off (0)
    assert_eq!(evs[4].meaning, KeyMeaning::Char('a'));
    assert_eq!((evs[4].mods.bits() >> 12) & 0b11, LayerMode::Off as u16);
}

#[test]
fn i05_focus_change_clears_latched_preserves_locked_and_held_fn() {
    let dev = TestInput::new_keyboard(vec![]);
    let mut pipe = InputPipeline::new(
        layer_test_keymap(),
        InputSettings::default(),
        &[],
        &[dev.info()],
    )
    .unwrap();
    let mut inputs = [dev];
    let mut out = Vec::new();

    let shift = usage(0xF0);
    let alpha = usage(0xF1);
    let fn_key = usage(0xF2);

    // Latch Shift, Lock Alpha, Hold Fn
    inputs[0].records.extend([
        rec_key(1, shift, KeyState::Press),
        rec_end(1),
        rec_key(2, shift, KeyState::Release),
        rec_end(2),
        rec_key(3, alpha, KeyState::Press),
        rec_end(3),
        rec_key(4, alpha, KeyState::Release),
        rec_end(4),
        rec_key(5, alpha, KeyState::Press),
        rec_end(5),
        rec_key(6, alpha, KeyState::Release),
        rec_end(6),
        rec_key(7, fn_key, KeyState::Press),
        rec_end(7),
    ]);
    pipe.poll_devices(&mut inputs, MonoTime::from_nanos(10), &mut out);

    assert_eq!(
        (pipe.current_mods().bits() >> 8) & 0b11,
        LayerMode::Latched as u16
    );
    assert_eq!(
        (pipe.current_mods().bits() >> 10) & 0b11,
        LayerMode::Locked as u16
    );
    assert_eq!(
        (pipe.current_mods().bits() >> 12) & 0b11,
        LayerMode::Held as u16
    );

    pipe.on_focus_changed();

    // Latched Shift cleared; Locked Alpha and Held Fn preserved!
    assert_eq!(
        (pipe.current_mods().bits() >> 8) & 0b11,
        LayerMode::Off as u16
    );
    assert_eq!(
        (pipe.current_mods().bits() >> 10) & 0b11,
        LayerMode::Locked as u16
    );
    assert_eq!(
        (pipe.current_mods().bits() >> 12) & 0b11,
        LayerMode::Held as u16
    );
}

#[test]
fn i06_repeat_timing_preemption_and_late_coalescing() {
    let dev = TestInput::new_keyboard(vec![]);
    let mut pipe = InputPipeline::new(
        host_us_keymap(),
        InputSettings::default(),
        &[],
        &[dev.info()],
    )
    .unwrap();
    let mut inputs = [dev];
    let mut out = Vec::new();
    let key_a = usage(0x04);
    let key_b = usage(0x05);

    let t0 = 1_000_000_u64;
    inputs[0]
        .records
        .extend([rec_key(t0, key_a, KeyState::Press), rec_end(t0)]);
    pipe.poll_devices(&mut inputs, MonoTime::from_nanos(t0), &mut out);

    // Before first repeat (t0 + delay - 1)
    out.clear();
    pipe.tick_timers(
        MonoTime::from_nanos(t0 + DEFAULT_REPEAT_DELAY_NS - 1),
        &mut out,
    );
    assert!(out.is_empty());

    // Exact first repeat k=1 at t0 + delay
    pipe.tick_timers(MonoTime::from_nanos(t0 + DEFAULT_REPEAT_DELAY_NS), &mut out);
    let evs = key_events(&out);
    assert_eq!(evs.len(), 1);
    assert_eq!(evs[0].action, KeyAction::Repeat);
    assert_eq!(evs[0].meaning, KeyMeaning::Char('a'));
    assert_eq!(
        evs[0].time,
        MonoTime::from_nanos(t0 + DEFAULT_REPEAT_DELAY_NS)
    );

    // Jump across multiple intervals: k=2 (+33ms), k=3 (+66ms), k=4 (+99ms) at t0 + delay + 100ms
    out.clear();
    pipe.tick_timers(
        MonoTime::from_nanos(t0 + DEFAULT_REPEAT_DELAY_NS + 100_000_000),
        &mut out,
    );
    let evs = key_events(&out);
    assert_eq!(evs.len(), 1);
    assert_eq!(
        evs[0].time,
        MonoTime::from_nanos(t0 + DEFAULT_REPEAT_DELAY_NS + 3 * DEFAULT_REPEAT_INTERVAL_NS)
    );
    assert_eq!(pipe.coalesced_repeats(), 2);

    // Pressing another normal key 'b' immediately stops 'a' repeat
    let t_b = t0 + DEFAULT_REPEAT_DELAY_NS + 110_000_000;
    inputs[0]
        .records
        .extend([rec_key(t_b, key_b, KeyState::Press), rec_end(t_b)]);
    out.clear();
    pipe.poll_devices(&mut inputs, MonoTime::from_nanos(t_b), &mut out);
    assert_eq!(key_events(&out)[0].meaning, KeyMeaning::Char('b'));

    // Advancing past 'a' next repeat does NOT repeat 'a'; only 'b' repeats at t_b + delay
    out.clear();
    pipe.tick_timers(
        MonoTime::from_nanos(t_b + DEFAULT_REPEAT_DELAY_NS - 1),
        &mut out,
    );
    assert!(out.is_empty());

    pipe.tick_timers(
        MonoTime::from_nanos(t_b + DEFAULT_REPEAT_DELAY_NS),
        &mut out,
    );
    let evs = key_events(&out);
    assert_eq!(evs.len(), 1);
    assert_eq!(evs[0].meaning, KeyMeaning::Char('b'));
}

#[test]
fn i07_long_press_exact_threshold_boundary() {
    let dev = TestInput::new_keyboard(vec![]);
    let mut pipe = InputPipeline::new(
        layer_test_keymap(),
        InputSettings::default(),
        &[],
        &[dev.info()],
    )
    .unwrap();
    let mut inputs = [dev];
    let mut out = Vec::new();
    let key_lp = usage(0x05);

    // Case 1: release at t0 + threshold - 1ns => Press + Release only
    let t0 = 10_000_u64;
    inputs[0].records.extend([
        rec_key(t0, key_lp, KeyState::Press),
        rec_end(t0),
        rec_key(
            t0 + DEFAULT_LONG_PRESS_THRESHOLD_NS - 1,
            key_lp,
            KeyState::Release,
        ),
        rec_end(t0 + DEFAULT_LONG_PRESS_THRESHOLD_NS - 1),
    ]);
    pipe.poll_devices(
        &mut inputs,
        MonoTime::from_nanos(t0 + DEFAULT_LONG_PRESS_THRESHOLD_NS - 1),
        &mut out,
    );
    let evs = key_events(&out);
    assert_eq!(evs.len(), 2);
    assert_eq!(evs[0].action, KeyAction::Press);
    assert_eq!(evs[1].action, KeyAction::Release);

    // Case 2: release at exact t0 + threshold => LongPress(t0+threshold) BEFORE Release(t0+threshold)
    out.clear();
    let t1 = 1_000_000_000_u64;
    inputs[0].records.extend([
        rec_key(t1, key_lp, KeyState::Press),
        rec_end(t1),
        rec_key(
            t1 + DEFAULT_LONG_PRESS_THRESHOLD_NS,
            key_lp,
            KeyState::Release,
        ),
        rec_end(t1 + DEFAULT_LONG_PRESS_THRESHOLD_NS),
    ]);
    pipe.poll_devices(
        &mut inputs,
        MonoTime::from_nanos(t1 + DEFAULT_LONG_PRESS_THRESHOLD_NS),
        &mut out,
    );
    let evs = key_events(&out);
    assert_eq!(evs.len(), 3);
    assert_eq!(evs[0].action, KeyAction::Press);
    assert_eq!(evs[1].action, KeyAction::LongPress);
    assert_eq!(
        evs[1].time,
        MonoTime::from_nanos(t1 + DEFAULT_LONG_PRESS_THRESHOLD_NS)
    );
    assert_eq!(evs[2].action, KeyAction::Release);
    assert_eq!(
        evs[2].time,
        MonoTime::from_nanos(t1 + DEFAULT_LONG_PRESS_THRESHOLD_NS)
    );
}

#[test]
fn i08_multi_instance_priority_order_packet_isolation_and_seat_dedup() {
    let kbd = TestInput::new_keyboard(vec![]);
    let buttons = TestInput::new_buttons(vec![ReservedKeyEntry {
        usage: DEFAULT_STOP_KEY,
        kind: ReservedKind::Stop,
    }]);
    let pipe = InputPipeline::new(
        host_us_keymap(),
        InputSettings::default(),
        &[ReservedKey {
            usage: DEFAULT_STOP_KEY,
            kind: ReservedKind::Stop,
        }],
        &[kbd.info(), buttons.info()],
    )
    .unwrap();
    // Instance 1 (has reserved keys) polled before instance 0.
    assert_eq!(pipe.poll_order(), &[1, 0]);

    let kbd2 = TestInput::new_keyboard(vec![]);
    let mut pipe2 = InputPipeline::new(
        host_us_keymap(),
        InputSettings::default(),
        &[],
        &[kbd.info(), kbd2.info(), buttons.info()],
    )
    .unwrap();
    assert_eq!(pipe2.poll_order(), &[2, 0, 1]);

    // Packet isolation across instances + seat-wide deduplication of same usage 'a'
    let mut inputs = [kbd, kbd2, buttons];
    let key_a = usage(0x04);
    let key_b = usage(0x05);

    // Instance 0 has partial packet (no PacketEnd yet); Instance 1 has complete packet.
    inputs[0]
        .records
        .push_back(rec_key(10, key_a, KeyState::Press));
    inputs[1]
        .records
        .extend([rec_key(12, key_b, KeyState::Press), rec_end(12)]);
    // Reserved key on instance 2 delivers immediately without PacketEnd and before others.
    inputs[2]
        .records
        .push_back(rec_key(15, DEFAULT_STOP_KEY, KeyState::Press));

    let mut out = Vec::new();
    pipe2.poll_devices(&mut inputs, MonoTime::from_nanos(20), &mut out);
    assert_eq!(out.len(), 2);
    assert!(matches!(
        out[0],
        PipelineAction::ReservedRecord { instance: 2, .. }
    ));
    assert!(matches!(
        out[1],
        PipelineAction::KeyEvent {
            event: KeyEvent {
                meaning: KeyMeaning::Char('b'),
                action: KeyAction::Press,
                ..
            },
            ..
        }
    ));

    // Now finish instance 0 packet AND press 'a' on instance 1 simultaneously
    out.clear();
    inputs[0].records.push_back(rec_end(25));
    inputs[1]
        .records
        .extend([rec_key(30, key_a, KeyState::Press), rec_end(30)]);
    pipe2.poll_devices(&mut inputs, MonoTime::from_nanos(35), &mut out);
    let evs = key_events(&out);
    assert_eq!(evs.len(), 1);
    assert_eq!(evs[0].meaning, KeyMeaning::Char('a'));
    assert_eq!(evs[0].action, KeyAction::Press);

    // Release 'a' on instance 0: still held on instance 1 => 0 Release events!
    out.clear();
    inputs[0]
        .records
        .extend([rec_key(40, key_a, KeyState::Release), rec_end(40)]);
    pipe2.poll_devices(&mut inputs, MonoTime::from_nanos(45), &mut out);
    assert!(out.is_empty());

    // Release 'a' on instance 1: last release => 1 Release event!
    inputs[1]
        .records
        .extend([rec_key(50, key_a, KeyState::Release), rec_end(50)]);
    pipe2.poll_devices(&mut inputs, MonoTime::from_nanos(55), &mut out);
    let evs = key_events(&out);
    assert_eq!(evs.len(), 1);
    assert_eq!(evs[0].meaning, KeyMeaning::Char('a'));
    assert_eq!(evs[0].action, KeyAction::Release);
}

#[test]
fn i09_dropped_resync_synthesizes_only_missing_releases_and_caps_query_state() {
    let dev = TestInput::new_keyboard(vec![]);
    let mut pipe = InputPipeline::new(
        host_us_keymap(),
        InputSettings::default(),
        &[ReservedKey {
            usage: DEFAULT_STOP_KEY,
            kind: ReservedKind::Stop,
        }],
        &[dev.info()],
    )
    .unwrap();
    let mut inputs = [dev];
    let mut out = Vec::new();
    let key_a = usage(0x04);
    let key_b = usage(0x05);
    let key_c = usage(0x06);

    // Press 'a' and 'b'
    inputs[0].records.extend([
        rec_key(10, key_a, KeyState::Press),
        rec_key(10, key_b, KeyState::Press),
        rec_end(10),
    ]);
    pipe.poll_devices(&mut inputs, MonoTime::from_nanos(10), &mut out);
    assert_eq!(key_events(&out).len(), 2);

    // Partial packet + Dropped + stale key before next PacketEnd + new packet after PacketEnd.
    // query_state reports > MAX_PRESSED (33) keys including key_a, key_c (unseen press), and DEFAULT_STOP_KEY,
    // while key_b is missing (was released during drop).
    out.clear();
    inputs[0].pressed.push(key_a);
    inputs[0].pressed.push(key_c);
    inputs[0].pressed.push(DEFAULT_STOP_KEY);
    for i in 0..(MAX_PRESSED) {
        inputs[0].pressed.push(usage(0x70 + i as u16));
    }
    inputs[0].records.extend([
        rec_key(20, key_c, KeyState::Press), // partial before Dropped (discarded)
        rec_dropped(21),
        rec_key(22, key_c, KeyState::Press), // between Dropped and PacketEnd (discarded)
        rec_end(23),
        rec_key(30, usage(0x07), KeyState::Press), // 'd' after recovery
        rec_end(30),
    ]);

    pipe.poll_devices(&mut inputs, MonoTime::from_nanos(35), &mut out);
    assert_eq!(pipe.dropped_resyncs(), 1);
    assert_eq!(pipe.query_state_truncated(), 1);
    // Must contain NO ReservedRecord and NO synthetic Press for key_c; only synthetic Release(key_b) + Press('d').
    assert!(
        out.iter()
            .all(|a| !matches!(a, PipelineAction::ReservedRecord { .. }))
    );
    let evs = key_events(&out);
    assert_eq!(evs.len(), 2);
    assert_eq!(evs[0].usage, key_b);
    assert_eq!(evs[0].action, KeyAction::Release);
    assert!(evs[0].synthetic);
    assert_eq!(evs[1].meaning, KeyMeaning::Char('d'));
    assert_eq!(evs[1].action, KeyAction::Press);
    assert!(!evs[1].synthetic);
}

#[test]
fn i10_input_epoch_changed_and_removed_flush_pressed_and_fn_preserving_latched_locked() {
    let dev0 = TestInput::new_keyboard(vec![]);
    let dev1 = TestInput::new_keyboard(vec![]);
    let mut pipe = InputPipeline::new(
        layer_test_keymap(),
        InputSettings::default(),
        &[],
        &[dev0.info(), dev1.info()],
    )
    .unwrap();
    let mut inputs = [dev0, dev1];
    let mut out = Vec::new();
    let shift = usage(0xF0);
    let alpha = usage(0xF1);
    let fn_key = usage(0xF2);
    let key_a = usage(0x04);

    // Latch Shift, Lock Alpha, hold Fn and press 'a' on dev0
    inputs[0].records.extend([
        rec_key(1, alpha, KeyState::Press),
        rec_end(1),
        rec_key(2, alpha, KeyState::Release),
        rec_end(2),
        rec_key(3, alpha, KeyState::Press),
        rec_end(3),
        rec_key(4, alpha, KeyState::Release),
        rec_end(4),
        rec_key(5, fn_key, KeyState::Press),
        rec_end(5),
        rec_key(6, key_a, KeyState::Press),
        rec_end(6),
        rec_key(7, shift, KeyState::Press),
        rec_end(7),
        rec_key(8, shift, KeyState::Release),
        rec_end(8),
        // Partial packet left open on dev0
        rec_key(9, usage(0x05), KeyState::Press),
    ]);
    pipe.poll_devices(&mut inputs, MonoTime::from_nanos(10), &mut out);
    assert_eq!(
        (pipe.current_mods().bits() >> 8) & 0b11,
        LayerMode::Latched as u16
    );
    assert_eq!(
        (pipe.current_mods().bits() >> 10) & 0b11,
        LayerMode::Locked as u16
    );
    assert_eq!(
        (pipe.current_mods().bits() >> 12) & 0b11,
        LayerMode::Held as u16
    );

    // EpochChanged on dev0 -> synthetic Release('a'), Fn -> Off, Shift Latched & Alpha Locked preserved!
    out.clear();
    let new_epoch = DeviceEpoch::new(2).unwrap();
    inputs[0]
        .events
        .push_back(InputEvent::epoch_changed(new_epoch));
    pipe.poll_devices(&mut inputs, MonoTime::from_nanos(20), &mut out);
    let evs = key_events(&out);
    assert_eq!(evs.len(), 1);
    assert_eq!(evs[0].usage, key_a);
    assert_eq!(evs[0].action, KeyAction::Release);
    assert!(evs[0].synthetic);
    assert_eq!(evs[0].time, MonoTime::from_nanos(20));
    assert_eq!((evs[0].mods.bits() >> 8) & 0b11, LayerMode::Latched as u16);
    assert_eq!((evs[0].mods.bits() >> 10) & 0b11, LayerMode::Locked as u16);
    assert_eq!((evs[0].mods.bits() >> 12) & 0b11, LayerMode::Off as u16);

    // Removed on dev1 after pressing Fn + key_a
    out.clear();
    inputs[1].records.extend([
        rec_key(25, fn_key, KeyState::Press),
        rec_key(26, key_a, KeyState::Press),
        rec_end(26),
    ]);
    pipe.poll_devices(&mut inputs, MonoTime::from_nanos(30), &mut out);
    out.clear();
    inputs[1].events.push_back(InputEvent::removed());
    pipe.poll_devices(&mut inputs, MonoTime::from_nanos(40), &mut out);
    let evs = key_events(&out);
    assert_eq!(evs.len(), 1);
    assert_eq!(evs[0].usage, key_a);
    assert_eq!(evs[0].action, KeyAction::Release);
    assert!(evs[0].synthetic);
    assert_eq!((evs[0].mods.bits() >> 12) & 0b11, LayerMode::Off as u16);
}

#[test]
fn i11_stop_key_priority0_preempts_without_packet_end_and_deduplicates() {
    let mut host = TestHost::new(vec![TestInput::new_buttons(vec![ReservedKeyEntry {
        usage: DEFAULT_STOP_KEY,
        kind: ReservedKind::Stop,
    }])]);
    let policy_table = PolicyTable::new(ServerConfig::v0_default(Epoch::new(1)).quotas).with_peer(
        PeerId(1),
        SessionRole::APPLICATION,
        None,
    );
    let mut loop_srv = ServerLoop::new(
        ServerLoopConfig::default(),
        policy_table,
        FocusLastPolicy::default(),
        &mut host,
    )
    .unwrap();

    // Establish session + view so foreground session is active
    let conn = host.transport.connect(PeerId(1));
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
    );
    loop_srv.run_until_idle(&mut host, 16);

    // 1. Stop Press (even without PacketEnd!) immediately sends 1 StopRequest(FocusedJobs)
    host.inputs[0]
        .records
        .push_back(rec_key(100, DEFAULT_STOP_KEY, KeyState::Press));
    let r = loop_srv.step_round(&mut host);
    assert_eq!(r.priority0_events, 1);
    assert_eq!(host.stop_port.requests.len(), 1);
    assert_eq!(
        host.stop_port.requests[0],
        StopRequest {
            peer: PeerId(1),
            scope: StopScope::FocusedJobs,
        }
    );

    // 2. Holding past long-press threshold, releasing, and Dropped resync send 0 extra requests!
    host.now = MonoTime::from_nanos(100 + DEFAULT_LONG_PRESS_THRESHOLD_NS + 100_000_000);
    host.inputs[0].records.extend([
        rec_key(host.now.as_nanos(), DEFAULT_STOP_KEY, KeyState::Release),
        rec_dropped(host.now.as_nanos() + 10),
        rec_end(host.now.as_nanos() + 20),
    ]);
    loop_srv.run_until_idle(&mut host, 8);
    assert_eq!(host.stop_port.requests.len(), 1);

    // 3. Second Press sends 2nd StopRequest
    host.inputs[0].records.push_back(rec_key(
        host.now.as_nanos() + 30,
        DEFAULT_STOP_KEY,
        KeyState::Press,
    ));
    loop_srv.step_round(&mut host);
    assert_eq!(host.stop_port.requests.len(), 2);
}

#[test]
fn i12_static_keymap_invariants_and_settings_validation() {
    let reserved = [ReservedKey {
        usage: DEFAULT_STOP_KEY,
        kind: ReservedKind::Stop,
    }];

    let host_us = host_us_keymap();
    assert_eq!(
        Keymap::new(
            host_us.layer_keys().to_vec(),
            host_us.entries().to_vec(),
            host_us.include_pc_modifiers(),
        ),
        Ok(host_us.clone())
    );
    assert!(host_us.validate_against_reserved(&reserved).is_ok());

    let layer_km = layer_test_keymap();
    assert_eq!(
        Keymap::new(
            layer_km.layer_keys().to_vec(),
            layer_km.entries().to_vec(),
            layer_km.include_pc_modifiers(),
        ),
        Ok(layer_km.clone())
    );
    assert!(layer_km.validate_against_reserved(&reserved).is_ok());

    // Negative validation cases: IncompleteLayerCoverage, ConflictingTimingKind, TimingOnEmptyEntry
    let key_a = usage(0x04);
    let shift_key = usage(0xF0);
    assert_eq!(
        Keymap::new(
            vec![],
            vec![KeyEntry {
                usage: key_a,
                layers: LayerMask::EMPTY,
                pc_shift: false,
                meaning: Some(KeyMeaning::Char('a')),
                timing: TimingKind::Repeat,
            }],
            true,
        ),
        Err(KeymapError::IncompleteLayerCoverage {
            usage: key_a,
            layers: LayerMask::EMPTY,
            pc_shift: true,
        })
    );
    assert_eq!(
        Keymap::new(
            vec![LayerKeyDef {
                usage: shift_key,
                layer: LayerKey::Shift,
            }],
            vec![
                KeyEntry {
                    usage: key_a,
                    layers: LayerMask::EMPTY,
                    pc_shift: false,
                    meaning: Some(KeyMeaning::Char('a')),
                    timing: TimingKind::Repeat,
                },
                KeyEntry {
                    usage: key_a,
                    layers: LayerMask::SHIFT,
                    pc_shift: false,
                    meaning: Some(KeyMeaning::Char('A')),
                    timing: TimingKind::LongPress,
                },
            ],
            false,
        ),
        Err(KeymapError::ConflictingTimingKind(key_a))
    );
    assert_eq!(
        Keymap::new(
            vec![],
            vec![KeyEntry {
                usage: key_a,
                layers: LayerMask::EMPTY,
                pc_shift: false,
                meaning: None,
                timing: TimingKind::LongPress,
            }],
            false,
        ),
        Err(KeymapError::TimingOnEmptyEntry {
            usage: key_a,
            layers: LayerMask::EMPTY,
            pc_shift: false,
        })
    );

    assert_eq!(
        InputSettings {
            repeat: Some(kosmo_server::RepeatParams {
                delay_ns: 0,
                interval_ns: 1,
            }),
            ..InputSettings::default()
        }
        .validate(),
        Err(KeymapError::InvalidRepeatParams)
    );
    assert_eq!(
        InputSettings {
            long_press: kosmo_server::LongPressParams { threshold_ns: 0 },
            ..InputSettings::default()
        }
        .validate(),
        Err(KeymapError::InvalidLongPressParams)
    );
}

#[test]
fn fc01_focus_change_cancels_repeat_and_long_press_and_drops_release_on_new_holder() {
    let mut host = TestHost::new(vec![TestInput::new_keyboard(vec![])]);
    let cfg = ServerLoopConfig {
        keymap: layer_test_keymap(),
        ..Default::default()
    };
    let policy_table = PolicyTable::new(cfg.base_config.quotas)
        .with_peer(PeerId(1), SessionRole::APPLICATION, None)
        .with_peer(PeerId(2), SessionRole::APPLICATION, None);

    let mut loop_srv =
        ServerLoop::new(cfg, policy_table, FocusLastPolicy::default(), &mut host).unwrap();

    // Connect client A (View A) and bind Seat + Keyboard
    let conn_a = host.transport.connect(PeerId(1));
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
        encode_req(
            ObjectId::SESSION,
            Request::CreateAppView {
                queued_before: 0,
                new_id: oid(5),
                version: 1,
                surface: oid(4),
            },
        ),
    ] {
        host.transport.push_call(conn_a, frame);
    }
    loop_srv.run_until_idle(&mut host, 16);
    while host.transport.pop_event(conn_a).is_some() {}

    // Press repeatable key_a AND long-press key_lp on View A at t=1000
    let key_a = usage(0x04);
    let key_lp = usage(0x05);
    host.now = MonoTime::from_nanos(1_000);
    host.inputs[0].records.extend([
        rec_key(1_000, key_a, KeyState::Press),
        rec_key(1_000, key_lp, KeyState::Press),
        rec_end(1_000),
    ]);
    loop_srv.step_round(&mut host);

    let ev_a_press = decode_evt(
        &host.transport.pop_event(conn_a).unwrap(),
        InterfaceId::Keyboard,
    );
    let ev_lp_press = decode_evt(
        &host.transport.pop_event(conn_a).unwrap(),
        InterfaceId::Keyboard,
    );
    assert!(matches!(
        ev_a_press,
        Event::KeyboardKey {
            event: KeyEvent {
                usage: u,
                action: KeyAction::Press,
                ..
            },
            ..
        } if u == key_a
    ));
    assert!(matches!(
        ev_lp_press,
        Event::KeyboardKey {
            event: KeyEvent {
                usage: u,
                action: KeyAction::Press,
                ..
            },
            ..
        } if u == key_lp
    ));

    // Connect client B (View B), moving focus to B while key_a and key_lp are still down (before t0 + threshold)
    let conn_b = host.transport.connect(PeerId(2));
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
        encode_req(
            ObjectId::SESSION,
            Request::CreateAppView {
                queued_before: 0,
                new_id: oid(5),
                version: 1,
                surface: oid(4),
            },
        ),
    ] {
        host.transport.push_call(conn_b, frame);
    }
    loop_srv.run_until_idle(&mut host, 16);

    // View A receives SyntheticRelease(key_a), SyntheticRelease(key_lp), then KeyboardLeave!
    let mut a_evts = Vec::new();
    while let Some(bytes) = host.transport.pop_event(conn_a) {
        a_evts.push(decode_evt(&bytes, InterfaceId::Keyboard));
    }
    assert!(matches!(
        a_evts.as_slice(),
        [
            Event::KeyboardKey {
                event: KeyEvent {
                    usage: u1,
                    action: KeyAction::Release,
                    synthetic: true,
                    ..
                },
                ..
            },
            Event::KeyboardKey {
                event: KeyEvent {
                    usage: u2,
                    action: KeyAction::Release,
                    synthetic: true,
                    ..
                },
                ..
            },
            Event::KeyboardLeave { .. }
        ] if *u1 == key_a && *u2 == key_lp
    ));

    // View B receives KeyboardEnter (plus its initial AppViewConfigure)
    let mut b_evts = Vec::new();
    while let Some(bytes) = host.transport.pop_event(conn_b) {
        b_evts.push(bytes);
    }
    assert!(b_evts.iter().any(|b| {
        decode_with_interface(b, InterfaceId::Keyboard, 1, Direction::Event)
            .is_ok_and(|(_, m)| matches!(m, Message::Event(Event::KeyboardEnter { .. })))
    }));

    // Advance clock past repeat & long-press thresholds: 0 Repeat and 0 LongPress delivered to old or new holder!
    host.now = MonoTime::from_nanos(1_000 + DEFAULT_LONG_PRESS_THRESHOLD_NS + 100_000_000);
    loop_srv.step_round(&mut host);
    assert!(host.transport.pop_event(conn_a).is_none());
    assert!(host.transport.pop_event(conn_b).is_none());

    // Physical releases of key_a and key_lp are NOT delivered to View B (or View A)!
    host.inputs[0].records.extend([
        rec_key(
            1_000 + DEFAULT_LONG_PRESS_THRESHOLD_NS + 100_000_000,
            key_a,
            KeyState::Release,
        ),
        rec_key(
            1_000 + DEFAULT_LONG_PRESS_THRESHOLD_NS + 100_000_000,
            key_lp,
            KeyState::Release,
        ),
        rec_end(1_000 + DEFAULT_LONG_PRESS_THRESHOLD_NS + 100_000_000),
    ]);
    loop_srv.step_round(&mut host);
    assert!(host.transport.pop_event(conn_a).is_none());
    assert!(host.transport.pop_event(conn_b).is_none());
}

#[test]
fn irq_timestamp_preserved_distinct_from_server_now() {
    let dev = TestInput::new_keyboard(vec![]);
    let mut pipe = InputPipeline::new(
        host_us_keymap(),
        InputSettings::default(),
        &[],
        &[dev.info()],
    )
    .unwrap();
    let mut inputs = [dev];
    let mut out = Vec::new();
    let key_a = usage(0x04);

    let irq_press_t = MonoTime::from_nanos(12_345);
    let irq_rel_t = MonoTime::from_nanos(23_456);
    let server_poll_now = MonoTime::from_nanos(99_999);

    inputs[0].records.extend([
        rec_key(irq_press_t.as_nanos(), key_a, KeyState::Press),
        rec_end(irq_press_t.as_nanos()),
        rec_key(irq_rel_t.as_nanos(), key_a, KeyState::Release),
        rec_end(irq_rel_t.as_nanos()),
    ]);
    pipe.poll_devices(&mut inputs, server_poll_now, &mut out);
    let evs = key_events(&out);
    assert_eq!(evs.len(), 2);
    assert_eq!(evs[0].time, irq_press_t);
    assert_eq!(evs[1].time, irq_rel_t);
}

#[allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "test helper decoding versioned Keyboard event"
)]
fn decode_evt_ver(bytes: &[u8], iface: InterfaceId, version: u32) -> Event {
    let (_, msg) = decode_with_interface(bytes, iface, version, Direction::Event).unwrap();
    match msg {
        Message::Event(evt) => evt,
        other => panic!("expected Event, got {other:?}"),
    }
}

#[allow(clippy::panic, reason = "test assertion helper")]
fn assert_kb_key(
    evt: Event,
    v2: bool,
    u: HidUsage,
    meaning: KeyMeaning,
    mods: ModSet,
    action: KeyAction,
    synthetic: bool,
) {
    let ev = match (v2, evt) {
        (true, Event::KeyboardKeyV2 { event, .. }) => event,
        (false, Event::KeyboardKey { event, .. }) => event,
        (_, other) => panic!("unexpected keyboard event {other:?} (v2={v2})"),
    };
    assert_eq!(
        (ev.usage, ev.meaning, ev.mods, ev.action, ev.synthetic),
        (u, meaning, mods, action, synthetic)
    );
}

fn connect_keyboard_view(
    host: &mut TestHost,
    loop_srv: &mut ServerLoop<FocusLastPolicy, Vec<u8>>,
    peer: PeerId,
    kb_version: u32,
) -> ConnId {
    let conn = host.transport.connect(peer);
    let calls = [
        (
            ObjectId::SESSION,
            Request::Hello {
                queued_before: 0,
                major: PROTOCOL_MAJOR,
                session_version: kb_version,
            },
        ),
        (
            ObjectId::SESSION,
            Request::Bind {
                queued_before: 0,
                interface: InterfaceId::Seat.number(),
                new_id: oid(2),
                version: 1,
            },
        ),
        (
            oid(2),
            Request::SeatGetKeyboard {
                queued_before: 0,
                new_id: oid(3),
                version: kb_version,
            },
        ),
        (
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 0,
                new_id: oid(4),
                version: 1,
            },
        ),
        (
            ObjectId::SESSION,
            Request::CreateAppView {
                queued_before: 0,
                new_id: oid(5),
                version: 1,
                surface: oid(4),
            },
        ),
    ];
    for (target, req) in calls {
        host.transport.push_call(conn, encode_req(target, req));
    }
    loop_srv.run_until_idle(host, 16);
    while host.transport.pop_event(conn).is_some() {}
    conn
}

#[test]
fn scroll_keys_deliver_named_on_v2_and_degrade_on_v1() {
    let scroll_cases = [
        (0x52_u16, NamedKey::UP),
        (0x51_u16, NamedKey::DOWN),
        (0x4B_u16, NamedKey::PAGE_UP),
        (0x4E_u16, NamedKey::PAGE_DOWN),
    ];
    let make_srv = || {
        let mut host = TestHost::new(vec![TestInput::new_keyboard(vec![])]);
        let cfg = ServerLoopConfig {
            base_config: ServerConfig::v0_v2(Epoch::new(1)),
            keymap: host_us_keymap(),
            ..Default::default()
        };
        let pt = PolicyTable::new(cfg.base_config.quotas)
            .with_peer(PeerId(1), SessionRole::APPLICATION, None)
            .with_peer(PeerId(2), SessionRole::APPLICATION, None);
        let srv = ServerLoop::new(cfg, pt, FocusLastPolicy::default(), &mut host).unwrap();
        (host, srv)
    };
    let pop_kb = |host: &mut TestHost, conn: ConnId, ver: u32| {
        decode_evt_ver(
            &host.transport.pop_event(conn).unwrap(),
            InterfaceId::Keyboard,
            ver,
        )
    };

    // Keyboard v2 peer receives NamedKey 10..=13 on Press, Repeat, and Release.
    let (mut host, mut srv) = make_srv();
    let conn = connect_keyboard_view(&mut host, &mut srv, PeerId(1), 2);
    let mut now = 1_000_u64;
    for (id, expected) in scroll_cases {
        let u = usage(id);
        host.now = MonoTime::from_nanos(now);
        host.inputs[0]
            .records
            .extend([rec_key(now, u, KeyState::Press), rec_end(now)]);
        srv.step_round(&mut host);
        assert_kb_key(
            pop_kb(&mut host, conn, 2),
            true,
            u,
            KeyMeaning::Named(expected),
            ModSet::EMPTY,
            KeyAction::Press,
            false,
        );

        now += DEFAULT_REPEAT_DELAY_NS + 1;
        host.now = MonoTime::from_nanos(now);
        srv.step_round(&mut host);
        assert_kb_key(
            pop_kb(&mut host, conn, 2),
            true,
            u,
            KeyMeaning::Named(expected),
            ModSet::EMPTY,
            KeyAction::Repeat,
            false,
        );

        now += 10_000;
        host.now = MonoTime::from_nanos(now);
        host.inputs[0]
            .records
            .extend([rec_key(now, u, KeyState::Release), rec_end(now)]);
        srv.step_round(&mut host);
        assert_kb_key(
            pop_kb(&mut host, conn, 2),
            true,
            u,
            KeyMeaning::Named(expected),
            ModSet::EMPTY,
            KeyAction::Release,
            false,
        );
        now += 10_000;
    }

    // Keyboard v1 peer degrades all 4 scroll keys to Char('\0') preserving HidUsage
    // and mods on Press, Repeat, Release, and SyntheticRelease, while v1 Left stays undegraded.
    let (mut host, mut srv) = make_srv();
    let conn = connect_keyboard_view(&mut host, &mut srv, PeerId(1), 1);
    let mut now = 1_000_u64;
    let left_u = usage(0x50);
    host.now = MonoTime::from_nanos(now);
    host.inputs[0].records.extend([
        rec_key(now, left_u, KeyState::Press),
        rec_key(now + 100, left_u, KeyState::Release),
        rec_end(now + 100),
    ]);
    srv.step_round(&mut host);
    assert_kb_key(
        pop_kb(&mut host, conn, 1),
        false,
        left_u,
        KeyMeaning::Named(NamedKey::LEFT),
        ModSet::EMPTY,
        KeyAction::Press,
        false,
    );
    let _ = pop_kb(&mut host, conn, 1);

    for (id, _) in scroll_cases {
        now += 10_000;
        let u = usage(id);
        host.now = MonoTime::from_nanos(now);
        host.inputs[0]
            .records
            .extend([rec_key(now, u, KeyState::Press), rec_end(now)]);
        srv.step_round(&mut host);
        assert_kb_key(
            pop_kb(&mut host, conn, 1),
            false,
            u,
            KeyMeaning::Char('\0'),
            ModSet::EMPTY,
            KeyAction::Press,
            false,
        );

        now += DEFAULT_REPEAT_DELAY_NS + 1;
        host.now = MonoTime::from_nanos(now);
        srv.step_round(&mut host);
        assert_kb_key(
            pop_kb(&mut host, conn, 1),
            false,
            u,
            KeyMeaning::Char('\0'),
            ModSet::EMPTY,
            KeyAction::Repeat,
            false,
        );

        now += 10_000;
        host.now = MonoTime::from_nanos(now);
        host.inputs[0]
            .records
            .extend([rec_key(now, u, KeyState::Release), rec_end(now)]);
        srv.step_round(&mut host);
        assert_kb_key(
            pop_kb(&mut host, conn, 1),
            false,
            u,
            KeyMeaning::Char('\0'),
            ModSet::EMPTY,
            KeyAction::Release,
            false,
        );
    }

    now += 10_000;
    let pgdn_u = usage(0x4E);
    host.now = MonoTime::from_nanos(now);
    host.inputs[0]
        .records
        .extend([rec_key(now, pgdn_u, KeyState::Press), rec_end(now)]);
    srv.step_round(&mut host);
    let _ = pop_kb(&mut host, conn, 1);
    let _ = connect_keyboard_view(&mut host, &mut srv, PeerId(2), 1);
    assert_kb_key(
        pop_kb(&mut host, conn, 1),
        false,
        pgdn_u,
        KeyMeaning::Char('\0'),
        ModSet::EMPTY,
        KeyAction::Release,
        true,
    );
    assert!(matches!(
        pop_kb(&mut host, conn, 1),
        Event::KeyboardLeave { .. }
    ));
}
