//! D3 port conformance tests (`DP01`–`DP10`, 10 checks / 20 cases) using a
//! reference in-memory [`MockDriver`] plus negative sensitivity assertions.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use kosmo_focus::ReservedKind;
use kosmo_proto::{MAX_FRAME, MAX_FRAME_V2};
use kosmo_server::{
    Accepted, Call, CommitId, ConnId, CopyFault, CopySource, DeviceEpoch, DeviceError,
    DisplayCapabilities, DisplayDevice, DisplayEvent, DisplayInfo, DisplayMode, HostPartsMut,
    InputDevice, InputDeviceInfo, InputEvent, InputKind, LayoutHint, MAX_COMMIT_RECTS, MAX_PRESSED,
    OutputId, OutputInfo, PORT_CHECK_COUNT, PanelPower, PeerId, PixelFormatSet, PortCheckId,
    PortConformanceDriver, ReservedKeyEntry, Scanout, ScanoutId, ScanoutRect, ServerHost,
    ServerWaitEnd, SessionTransport, StopError, StopId, StopPort, StopProgress, StopReport,
    StopRequest, TransformSet, TransportError, run_port_conformance,
};
use kosmo_types::{HidUsage, InputRecord, MonoTime, PixelFormat};

#[derive(Clone, Debug)]
struct MockScanout {
    info: Scanout,
    pixels: Vec<u8>,
}

#[derive(Clone, Debug)]
struct MockDisplay {
    epoch: DeviceEpoch,
    capabilities: DisplayCapabilities,
    outputs: Vec<OutputInfo>,
    holder: bool,
    scanouts: BTreeMap<ScanoutId, MockScanout>,
    in_flight: BTreeMap<OutputId, CommitId>,
    events: VecDeque<DisplayEvent>,
    next_scanout_id: u64,
    next_commit_id: u64,
}

impl MockDisplay {
    #[allow(
        clippy::unwrap_used,
        reason = "1 is a valid non-zero DeviceEpoch in test mock"
    )]
    fn new() -> Self {
        Self {
            epoch: DeviceEpoch::new(1).unwrap(),
            capabilities: DisplayCapabilities {
                vblank: true,
                released: true,
                max_scanouts: 2,
                panel_power: true,
            },
            outputs: vec![OutputInfo {
                id: OutputId(0),
                mode: DisplayMode {
                    width: 64,
                    height: 48,
                    refresh_mhz: 60_000,
                },
                formats: PixelFormatSet::from_format(PixelFormat::Xrgb8888)
                    .with(PixelFormat::Rgba8Premul),
                transforms: TransformSet::IDENTITY,
            }],
            holder: true,
            scanouts: BTreeMap::new(),
            in_flight: BTreeMap::new(),
            events: VecDeque::new(),
            next_scanout_id: 1,
            next_commit_id: 1,
        }
    }

    fn output_info(&self, id: OutputId) -> Option<&OutputInfo> {
        self.outputs.iter().find(|o| o.id == id)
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
        if !self.holder {
            return Err(DeviceError::NotHolder);
        }
        let out = *self
            .output_info(output)
            .ok_or(DeviceError::InvalidArgument)?;
        if !out.formats.contains(format) {
            return Err(DeviceError::Unsupported);
        }
        let existing = self
            .scanouts
            .values()
            .filter(|s| s.info.output == output && s.info.epoch == self.epoch)
            .count();
        if existing >= self.capabilities.max_scanouts as usize {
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
            MockScanout {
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
        if !self.holder {
            return Err(DeviceError::NotHolder);
        }
        let entry = self
            .scanouts
            .get_mut(&scanout)
            .ok_or(DeviceError::StaleHandle)?;
        if entry.info.epoch != self.epoch {
            return Err(DeviceError::StaleHandle);
        }
        if !rect.fits_in(entry.info.width, entry.info.height) {
            return Err(DeviceError::InvalidArgument);
        }
        let bpp = entry.info.format.bytes_per_pixel();
        let row_bytes = rect.width * bpp;
        if src_stride < row_bytes
            || src.len() < ((rect.height - 1) * src_stride + row_bytes) as usize
        {
            return Err(DeviceError::InvalidArgument);
        }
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
        let out = *self
            .output_info(output)
            .ok_or(DeviceError::InvalidArgument)?;
        if !self.holder {
            return Err(DeviceError::NotHolder);
        }
        let entry = self
            .scanouts
            .get(&scanout)
            .ok_or(DeviceError::StaleHandle)?;
        if entry.info.epoch != self.epoch {
            return Err(DeviceError::StaleHandle);
        }
        if entry.info.output != output {
            return Err(DeviceError::InvalidArgument);
        }
        if damage.len() > MAX_COMMIT_RECTS {
            return Err(DeviceError::InvalidArgument);
        }
        for rect in damage {
            if !rect.fits_in(out.mode.width, out.mode.height) {
                return Err(DeviceError::InvalidArgument);
            }
        }
        if self.in_flight.contains_key(&output) {
            return Err(DeviceError::Busy);
        }
        let id = CommitId(self.next_commit_id);
        self.next_commit_id += 1;
        self.in_flight.insert(output, id);
        Ok(id)
    }

    fn set_power(&mut self, output: OutputId, _power: PanelPower) -> Result<(), DeviceError> {
        if !self.capabilities.panel_power {
            return Err(DeviceError::Unsupported);
        }
        if self.output_info(output).is_none() {
            return Err(DeviceError::InvalidArgument);
        }
        Ok(())
    }

    fn take_events(&mut self, out: &mut Vec<DisplayEvent>) -> usize {
        let mut count = 0;
        while let Some(ev) = self.events.pop_front() {
            out.push(ev);
            count += 1;
        }
        count
    }
}

#[derive(Clone, Debug)]
struct MockInput {
    epoch: DeviceEpoch,
    records: VecDeque<InputRecord>,
    pressed: Vec<HidUsage>,
    events: VecDeque<InputEvent>,
    discard_records_on_epoch_change: bool,
}

impl MockInput {
    #[allow(
        clippy::unwrap_used,
        reason = "1 is a valid non-zero DeviceEpoch in test mock"
    )]
    fn new() -> Self {
        Self {
            epoch: DeviceEpoch::new(1).unwrap(),
            records: VecDeque::new(),
            pressed: Vec::new(),
            events: VecDeque::new(),
            discard_records_on_epoch_change: true,
        }
    }
}

impl InputDevice for MockInput {
    fn info(&self) -> InputDeviceInfo {
        InputDeviceInfo {
            epoch: self.epoch,
            kind: InputKind::Keyboard,
            layout: LayoutHint(1),
            reserved_keys: vec![ReservedKeyEntry {
                usage: HidUsage::new(0x07, 0x45),
                kind: ReservedKind::Stop,
            }],
        }
    }

    fn take_records(&mut self, out: &mut Vec<InputRecord>) -> usize {
        let mut count = 0;
        while let Some(r) = self.records.pop_front() {
            out.push(r);
            count += 1;
        }
        count
    }

    fn query_state(&self, out: &mut Vec<HidUsage>) -> Result<(), DeviceError> {
        let take = self.pressed.len().min(MAX_PRESSED);
        out.extend_from_slice(&self.pressed[..take]);
        Ok(())
    }

    fn take_events(&mut self, out: &mut Vec<InputEvent>) -> usize {
        let mut count = 0;
        while let Some(ev) = self.events.pop_front() {
            out.push(ev);
            count += 1;
        }
        count
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct MockMem {
    id: u64,
    bytes: Vec<u8>,
}

#[derive(Clone, Debug, Default)]
struct MockConn {
    queued: VecDeque<Vec<u8>>,
    calls: VecDeque<(Vec<u8>, Option<MockMem>)>,
    replies: VecDeque<Vec<u8>>,
    events: VecDeque<Vec<u8>>,
    events_taken: u64,
    closed: bool,
}

#[derive(Clone, Debug, Default)]
struct MockTransport {
    accepts: VecDeque<Accepted>,
    ended: VecDeque<ConnId>,
    conns: BTreeMap<ConnId, MockConn>,
    faulted_mem_ids: BTreeSet<u64>,
    truncate_oversized_frames: bool,
    cap_at_v1_max_frame: bool,
    next_conn_id: u64,
    next_mem_id: u64,
}

impl MockTransport {
    fn new() -> Self {
        Self {
            accepts: VecDeque::new(),
            ended: VecDeque::new(),
            conns: BTreeMap::new(),
            faulted_mem_ids: BTreeSet::new(),
            truncate_oversized_frames: false,
            cap_at_v1_max_frame: false,
            next_conn_id: 1,
            next_mem_id: 1,
        }
    }

    fn frame_cap(&self) -> usize {
        if self.cap_at_v1_max_frame {
            MAX_FRAME
        } else {
            MAX_FRAME_V2
        }
    }

    fn enqueue_client_queued(&mut self, conn: ConnId, frame: Vec<u8>) {
        let cap = self.frame_cap();
        let Some(c) = self.conns.get_mut(&conn) else {
            return;
        };
        if frame.len() > cap {
            if self.truncate_oversized_frames {
                c.queued.push_back(frame[..cap].to_vec());
            } else {
                // Keep in queue so MockTransport::take_queued enforces the frame cap guard.
                c.queued.push_back(frame);
            }
            return;
        }
        c.queued.push_back(frame);
    }
}

impl SessionTransport for MockTransport {
    type Memory = MockMem;

    fn accept(&mut self) -> Option<Accepted> {
        self.accepts.pop_front()
    }

    fn take_call(&mut self, conn: ConnId, out: &mut [u8]) -> Option<Call<Self::Memory>> {
        let cap = self.frame_cap();
        let c = self.conns.get_mut(&conn)?;
        let (frame, mem) = c.calls.pop_front()?;
        if frame.len() > out.len() || frame.len() > cap {
            return None;
        }
        out[..frame.len()].copy_from_slice(&frame);
        Some(Call {
            len: frame.len(),
            memory: mem,
        })
    }

    fn take_queued(&mut self, conn: ConnId, out: &mut [u8]) -> Option<usize> {
        let cap = self.frame_cap();
        let c = self.conns.get_mut(&conn)?;
        let frame = c.queued.pop_front()?;
        if frame.len() > out.len() || frame.len() > cap {
            return None;
        }
        out[..frame.len()].copy_from_slice(&frame);
        Some(frame.len())
    }

    fn reply(&mut self, conn: ConnId, frame: &[u8]) -> Result<(), TransportError> {
        if frame.len() > self.frame_cap() {
            return Err(TransportError::TooLarge);
        }
        let c = self
            .conns
            .get_mut(&conn)
            .ok_or(TransportError::UnknownConn)?;
        if c.closed {
            return Err(TransportError::Closed);
        }
        c.replies.push_back(frame.to_vec());
        Ok(())
    }

    fn post(&mut self, conn: ConnId, frame: &[u8]) -> Result<(), TransportError> {
        if frame.len() > self.frame_cap() {
            return Err(TransportError::TooLarge);
        }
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
        mem: &Self::Memory,
        src: CopySource,
        dst: &mut [u8],
        dst_stride: u32,
    ) -> Result<(), CopyFault> {
        if self.faulted_mem_ids.contains(&mem.id) {
            return Err(CopyFault::MappingFault);
        }
        if src.width == 0 || src.height == 0 || src.bytes_per_pixel == 0 {
            return Err(CopyFault::OutOfBounds);
        }
        let row_bytes = src
            .width
            .checked_mul(src.bytes_per_pixel)
            .ok_or(CopyFault::OutOfBounds)?;
        let x_bytes = src
            .x
            .checked_mul(src.bytes_per_pixel)
            .ok_or(CopyFault::OutOfBounds)?;
        if src.stride < x_bytes.saturating_add(row_bytes) || dst_stride < row_bytes {
            return Err(CopyFault::OutOfBounds);
        }
        for r in 0..src.height {
            let src_start =
                src.offset as usize + (src.y + r) as usize * src.stride as usize + x_bytes as usize;
            let src_end = src_start + row_bytes as usize;
            let dst_start = r as usize * dst_stride as usize;
            let dst_end = dst_start + row_bytes as usize;
            let s = mem
                .bytes
                .get(src_start..src_end)
                .ok_or(CopyFault::OutOfBounds)?;
            let d = dst
                .get_mut(dst_start..dst_end)
                .ok_or(CopyFault::OutOfBounds)?;
            d.copy_from_slice(s);
        }
        Ok(())
    }

    fn drop_memory(&mut self, _mem: Self::Memory) {}
}

#[derive(Clone, Debug)]
struct MockStopPort {
    capacity: usize,
    in_flight: usize,
    next_id: u64,
    reports: VecDeque<StopReport>,
}

impl MockStopPort {
    fn new(capacity: usize) -> Self {
        Self {
            capacity,
            in_flight: 0,
            next_id: 1,
            reports: VecDeque::new(),
        }
    }
}

impl StopPort for MockStopPort {
    fn request(&mut self, _req: StopRequest) -> Result<StopId, StopError> {
        if self.in_flight >= self.capacity {
            return Err(StopError::Full);
        }
        let id = StopId(self.next_id);
        self.next_id += 1;
        self.in_flight += 1;
        Ok(id)
    }

    fn take_reports(&mut self, out: &mut Vec<StopReport>) -> usize {
        let mut count = 0;
        while let Some(r) = self.reports.pop_front() {
            out.push(r);
            count += 1;
        }
        count
    }
}

struct MockHost {
    now_ns: u64,
    work_ready: bool,
    always_return_idle_even_when_ready: bool,
    displays: [MockDisplay; 1],
    inputs: [MockInput; 1],
    transport: MockTransport,
    stop: MockStopPort,
}

impl MockHost {
    fn new() -> Self {
        Self {
            now_ns: 0,
            work_ready: false,
            always_return_idle_even_when_ready: false,
            displays: [MockDisplay::new()],
            inputs: [MockInput::new()],
            transport: MockTransport::new(),
            stop: MockStopPort::new(4),
        }
    }
}

impl ServerHost for MockHost {
    type Display = MockDisplay;
    type Input = MockInput;
    type Transport = MockTransport;
    type Stop = MockStopPort;

    fn now(&self) -> MonoTime {
        MonoTime::from_nanos(self.now_ns)
    }

    fn wait(&mut self, deadline: Option<MonoTime>) -> ServerWaitEnd {
        if self.work_ready && !self.always_return_idle_even_when_ready {
            self.work_ready = false;
            return ServerWaitEnd::Ready;
        }
        match deadline {
            Some(_) => ServerWaitEnd::Deadline,
            None => ServerWaitEnd::Idle,
        }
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
        &self.stop
    }

    fn stop_port_mut(&mut self) -> &mut Self::Stop {
        &mut self.stop
    }

    fn parts_mut(
        &mut self,
    ) -> HostPartsMut<'_, Self::Display, Self::Input, Self::Transport, Self::Stop> {
        HostPartsMut {
            displays: &mut self.displays,
            inputs: &mut self.inputs,
            transport: &mut self.transport,
            stop_port: &mut self.stop,
        }
    }
}

struct MockDriver {
    host: MockHost,
    always_idle_fault: bool,
    keep_stale_input_records: bool,
    truncate_oversized_frames: bool,
    cap_at_v1_max_frame: bool,
}

impl MockDriver {
    fn new() -> Self {
        Self {
            host: MockHost::new(),
            always_idle_fault: false,
            keep_stale_input_records: false,
            truncate_oversized_frames: false,
            cap_at_v1_max_frame: false,
        }
    }
}

impl PortConformanceDriver for MockDriver {
    type Host = MockHost;

    fn reset(&mut self) {
        self.host = MockHost::new();
        self.host.always_return_idle_even_when_ready = self.always_idle_fault;
        self.host.inputs[0].discard_records_on_epoch_change = !self.keep_stale_input_records;
        self.host.transport.truncate_oversized_frames = self.truncate_oversized_frames;
        self.host.transport.cap_at_v1_max_frame = self.cap_at_v1_max_frame;
    }

    fn host(&mut self) -> &mut Self::Host {
        &mut self.host
    }

    fn advance_clock(&mut self, delta_ns: u64) {
        self.host.now_ns = self.host.now_ns.saturating_add(delta_ns);
    }

    fn make_host_work_ready(&mut self) {
        self.host.work_ready = true;
    }

    fn complete_display_commit(&mut self, output: OutputId, commit: CommitId) {
        let now = self.host.now();
        let d = &mut self.host.displays[0];
        if d.in_flight.get(&output) == Some(&commit) {
            d.in_flight.remove(&output);
            d.events.push_back(DisplayEvent::completed(commit, now));
        }
    }

    fn trigger_holder_lost(&mut self) {
        let d = &mut self.host.displays[0];
        d.holder = false;
        d.in_flight.clear();
        d.events.push_back(DisplayEvent::holder_lost());
    }

    #[allow(
        clippy::unwrap_used,
        reason = "incremented epoch is non-zero in test mock"
    )]
    fn trigger_display_epoch_change(&mut self) -> DeviceEpoch {
        let d = &mut self.host.displays[0];
        let next = DeviceEpoch::new(d.epoch.get() + 1).unwrap();
        d.epoch = next;
        d.holder = true;
        d.in_flight.clear();
        d.events.push_back(DisplayEvent::epoch_changed(next));
        next
    }

    fn set_panel_power_supported(&mut self, supported: bool) -> bool {
        self.host.displays[0].capabilities.panel_power = supported;
        true
    }

    fn push_input_records(&mut self, records: &[InputRecord]) {
        self.host.inputs[0].records.extend(records.iter().copied());
    }

    #[allow(
        clippy::unwrap_used,
        reason = "incremented epoch is non-zero in test mock"
    )]
    fn trigger_input_epoch_change(&mut self) -> DeviceEpoch {
        let inp = &mut self.host.inputs[0];
        let next = DeviceEpoch::new(inp.epoch.get() + 1).unwrap();
        inp.epoch = next;
        if inp.discard_records_on_epoch_change {
            inp.records.clear();
        }
        inp.events.push_back(InputEvent::epoch_changed(next));
        next
    }

    fn trigger_input_removed(&mut self) {
        let inp = &mut self.host.inputs[0];
        if inp.discard_records_on_epoch_change {
            inp.records.clear();
        }
        inp.events.push_back(InputEvent::removed());
    }

    fn set_input_pressed_count(&mut self, count: usize) {
        let inp = &mut self.host.inputs[0];
        inp.pressed.clear();
        for i in 0..count {
            inp.pressed.push(HidUsage::new(0x07, (4 + i) as u16));
        }
    }

    fn connect_peer(&mut self, peer: PeerId) {
        let t = &mut self.host.transport;
        let conn = ConnId(t.next_conn_id);
        t.next_conn_id += 1;
        t.conns.insert(conn, MockConn::default());
        t.accepts.push_back(Accepted { conn, peer });
    }

    fn send_client_queued(&mut self, conn: ConnId, frame: &[u8]) {
        self.host
            .transport
            .enqueue_client_queued(conn, frame.to_vec());
    }

    fn send_client_call(&mut self, conn: ConnId, frame: &[u8], memory: Option<&[u8]>) {
        let t = &mut self.host.transport;
        let mem = memory.map(|bytes| {
            let id = t.next_mem_id;
            t.next_mem_id += 1;
            MockMem {
                id,
                bytes: bytes.to_vec(),
            }
        });
        if let Some(c) = t.conns.get_mut(&conn) {
            c.calls.push_back((frame.to_vec(), mem));
        }
    }

    fn send_client_oversized_frame(&mut self, conn: ConnId, len: usize) {
        self.host
            .transport
            .enqueue_client_queued(conn, vec![0; len]);
    }

    fn recv_client_reply(&mut self, conn: ConnId) -> Option<Vec<u8>> {
        self.host
            .transport
            .conns
            .get_mut(&conn)
            .and_then(|c| c.replies.pop_front())
    }

    fn recv_client_event(&mut self, conn: ConnId) -> Option<Vec<u8>> {
        let c = self.host.transport.conns.get_mut(&conn)?;
        let ev = c.events.pop_front()?;
        c.events_taken += 1;
        Some(ev)
    }

    fn fault_memory(&mut self, mem: &MockMem) {
        self.host.transport.faulted_mem_ids.insert(mem.id);
    }

    fn disconnect_peer(&mut self, conn: ConnId) {
        if let Some(c) = self.host.transport.conns.get_mut(&conn) {
            c.closed = true;
            self.host.transport.ended.push_back(conn);
        }
    }

    fn stop_reserved_capacity(&self) -> usize {
        self.host.stop.capacity
    }

    fn complete_stop(&mut self, id: StopId, progress: StopProgress) {
        self.host.stop.in_flight = self.host.stop.in_flight.saturating_sub(1);
        self.host
            .stop
            .reports
            .push_back(StopReport { id, progress });
    }
}

#[test]
fn reference_mock_passes_all_10_port_checks_and_20_cases() {
    let mut driver = MockDriver::new();
    let report = run_port_conformance(&mut driver);
    assert_eq!(report.len(), PORT_CHECK_COUNT);
    assert_eq!(report.case_count(), 20);
    assert_eq!(report.passed_checks(), 10);
    assert_eq!(report.passed_cases(), 20);
    assert!(
        report.all_passed(),
        "port conformance failures: {:?}",
        report.checks
    );
}

#[test]
fn broken_wait_mock_fails_dp01_and_stale_records_mock_fails_dp08() {
    let mut broken_wait = MockDriver::new();
    broken_wait.always_idle_fault = true;
    let r1 = run_port_conformance(&mut broken_wait);
    assert!(!r1.all_passed());
    let dp01 = r1
        .checks
        .iter()
        .find(|c| c.id == PortCheckId::Dp01)
        .unwrap();
    assert!(!dp01.passed());

    let mut stale_input = MockDriver::new();
    stale_input.keep_stale_input_records = true;
    let r8 = run_port_conformance(&mut stale_input);
    assert!(!r8.all_passed());
    let dp08 = r8
        .checks
        .iter()
        .find(|c| c.id == PortCheckId::Dp08)
        .unwrap();
    assert!(dp08.positive.is_ok());
    assert!(dp08.negative.is_err());

    let mut truncating_transport = MockDriver::new();
    truncating_transport.truncate_oversized_frames = true;
    let r9 = run_port_conformance(&mut truncating_transport);
    assert!(!r9.all_passed());
    let dp09 = r9
        .checks
        .iter()
        .find(|c| c.id == PortCheckId::Dp09)
        .unwrap();
    assert!(dp09.positive.is_ok());
    assert!(dp09.negative.is_err());

    let mut v1_capped_transport = MockDriver::new();
    v1_capped_transport.cap_at_v1_max_frame = true;
    let r9_cap = run_port_conformance(&mut v1_capped_transport);
    assert!(!r9_cap.all_passed());
    let dp09_cap = r9_cap
        .checks
        .iter()
        .find(|c| c.id == PortCheckId::Dp09)
        .unwrap();
    assert!(dp09_cap.positive.is_err());
}
