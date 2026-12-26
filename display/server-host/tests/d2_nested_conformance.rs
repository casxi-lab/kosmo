//! Nested host backend port conformance (`PortConformanceDriver` across all 10
//! checks / 20 cases) and stand-in window integration tests.

use kosmo_proto::{
    DamageRectList, Direction, Event, InterfaceId, MAX_FRAME, Message, ObjectId, ObjectTable,
    PROTOCOL_MAJOR, RawDamageRect, ReplyStatus, Request, SessionRole, decode_event,
    decode_with_interface, encode_message,
};
use kosmo_server::{
    CommitId, ConnId, DEFAULT_STOP_KEY, DeviceEpoch, DeviceError, DisplayDevice, DisplayEvent,
    InputDevice, MAX_OUTPUTS, MAX_PRESSED, OutputId, PORT_CHECK_COUNT, PanelPower, PeerId,
    PixelFormatSet, PolicyTable, PortConformanceDriver, ScanoutRect, ServerHost, ServerLoop,
    ServerLoopConfig, StopId, StopProgress, run_port_conformance,
};
use kosmo_server_headless::{
    FullscreenPolicy, HeadlessMemory, HeadlessSessionTransport, HeadlessStopPort, PixelDigest,
};
use kosmo_server_host::{
    HostEvent, HostWindowError, NestedCommitTiming, NestedDisplayConfig, NestedDisplayDevice,
    NestedInputDevice, NestedOutputConfig, NestedServerHost, StandInWindow, has_preview_disclaimer,
    keycode_to_hid_usage, server_loop_config,
};
use kosmo_types::{
    BufferDesc, Epoch, HidUsage, InputRecord, KeyAction, KeyMeaning, MonoTime, NamedKey,
    PixelFormat,
};
use winit::keyboard::KeyCode;

#[allow(
    clippy::expect_used,
    reason = "1 is a compile-time constant non-zero DeviceEpoch"
)]
const DEFAULT_EPOCH: DeviceEpoch = DeviceEpoch::new(1).expect("1 is non-zero");

fn next_epoch(current: DeviceEpoch) -> DeviceEpoch {
    let next = current.get().checked_add(1).unwrap_or(1);
    DeviceEpoch::new(next).unwrap_or(DEFAULT_EPOCH)
}

#[allow(clippy::unwrap_used, reason = "test helper encoding valid Request")]
fn encode_req(object: ObjectId, req: Request) -> Vec<u8> {
    let mut buf = [0_u8; MAX_FRAME];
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

struct NestedConformanceDriver {
    host: NestedServerHost<StandInWindow, HeadlessSessionTransport>,
}

impl NestedConformanceDriver {
    fn new() -> Self {
        Self {
            host: Self::fresh_host(),
        }
    }

    #[allow(
        clippy::unwrap_used,
        reason = "test driver constructs valid StandInWindow configuration"
    )]
    fn fresh_host() -> NestedServerHost<StandInWindow, HeadlessSessionTransport> {
        let disp_cfg = NestedDisplayConfig::new(64, 48, 1)
            .with_commit_timing(NestedCommitTiming::Deferred)
            .with_formats(
                PixelFormatSet::from_format(PixelFormat::Xrgb8888).with(PixelFormat::Rgba8Premul),
            );
        let display = NestedDisplayDevice::new(disp_cfg, StandInWindow::new()).unwrap();
        NestedServerHost::new(
            vec![display],
            vec![NestedInputDevice::new(DEFAULT_STOP_KEY)],
            HeadlessSessionTransport::new(),
            HeadlessStopPort::new(4),
        )
    }
}

impl PortConformanceDriver for NestedConformanceDriver {
    type Host = NestedServerHost<StandInWindow, HeadlessSessionTransport>;

    fn reset(&mut self) {
        self.host = Self::fresh_host();
    }

    fn host(&mut self) -> &mut Self::Host {
        &mut self.host
    }

    fn advance_clock(&mut self, delta_ns: u64) {
        let target = self.host.now().saturating_add_nanos(delta_ns);
        self.host.advance_now(target);
    }

    fn make_host_work_ready(&mut self) {
        self.host.set_forced_work_ready(true);
    }

    fn complete_display_commit(&mut self, output: OutputId, commit: CommitId) {
        if let Some(disp) = self.host.displays_mut().first_mut() {
            let _ = disp.complete_commit(output, Some(commit));
        }
    }

    fn trigger_holder_lost(&mut self) {
        if let Some(disp) = self.host.displays_mut().first_mut() {
            disp.trigger_holder_lost();
        }
    }

    fn trigger_display_epoch_change(&mut self) -> DeviceEpoch {
        let Some(disp) = self.host.displays_mut().first_mut() else {
            return DEFAULT_EPOCH;
        };
        let next = next_epoch(disp.epoch());
        disp.trigger_epoch_changed(next);
        next
    }

    fn set_panel_power_supported(&mut self, supported: bool) -> bool {
        if let Some(disp) = self.host.displays_mut().first_mut() {
            disp.set_panel_power_supported(supported);
            true
        } else {
            false
        }
    }

    fn push_input_records(&mut self, records: &[InputRecord]) {
        if let Some(inp) = self.host.inputs_mut().first_mut() {
            inp.inject_records(records);
        }
    }

    fn trigger_input_epoch_change(&mut self) -> DeviceEpoch {
        let Some(inp) = self.host.inputs_mut().first_mut() else {
            return DEFAULT_EPOCH;
        };
        let next = next_epoch(inp.info().epoch);
        inp.trigger_epoch_changed(next);
        next
    }

    fn trigger_input_removed(&mut self) {
        if let Some(inp) = self.host.inputs_mut().first_mut() {
            inp.trigger_removed();
        }
    }

    fn set_input_pressed_count(&mut self, count: usize) {
        if let Some(inp) = self.host.inputs_mut().first_mut() {
            let pressed = (0..count)
                .map(|i| {
                    let usage_id = u16::try_from(i.saturating_add(4)).unwrap_or(u16::MAX);
                    HidUsage::new(0x07, usage_id)
                })
                .collect();
            inp.set_pressed_override(pressed);
        }
    }

    fn connect_peer(&mut self, peer: PeerId) {
        let _ = self.host.transport_mut().connect_client(peer);
    }

    fn send_client_queued(&mut self, conn: ConnId, frame: &[u8]) {
        let _ = self.host.transport_mut().client_send_queued(conn, frame);
    }

    fn send_client_call(&mut self, conn: ConnId, frame: &[u8], memory: Option<&[u8]>) {
        let _ = self
            .host
            .transport_mut()
            .client_send_call(conn, frame, memory);
    }

    fn send_client_oversized_frame(&mut self, conn: ConnId, len: usize) {
        self.host.transport_mut().inject_oversized_queued(conn, len);
    }

    fn recv_client_reply(&mut self, conn: ConnId) -> Option<Vec<u8>> {
        self.host.transport_mut().client_recv_reply(conn)
    }

    fn recv_client_event(&mut self, conn: ConnId) -> Option<Vec<u8>> {
        self.host.transport_mut().client_recv_event(conn)
    }

    fn fault_memory(&mut self, mem: &HeadlessMemory) {
        self.host.transport_mut().fault_memory(mem.id());
    }

    fn disconnect_peer(&mut self, conn: ConnId) {
        self.host.transport_mut().client_disconnect(conn);
    }

    fn stop_reserved_capacity(&self) -> usize {
        self.host.stop_port().capacity()
    }

    fn complete_stop(&mut self, id: StopId, progress: StopProgress) {
        self.host.stop_port_mut().complete_stop(id, progress);
    }
}

#[test]
fn nested_host_passes_full_port_conformance_suite() {
    let mut driver = NestedConformanceDriver::new();
    let report = run_port_conformance(&mut driver);
    assert_eq!(report.len(), PORT_CHECK_COUNT);
    assert_eq!(report.case_count(), 20);
    assert_eq!(report.passed_checks(), 10);
    assert_eq!(report.passed_cases(), 20);
    assert!(
        report.all_passed(),
        "nested port conformance failures: {:?}",
        report.checks
    );
}

#[test]
fn timer_driven_vblank_completed_and_released_follow_backend_clock() {
    let cfg = NestedDisplayConfig::new(16, 16, 1);
    let mut host = NestedServerHost::with_config(
        cfg,
        StandInWindow::new(),
        DEFAULT_STOP_KEY,
        HeadlessSessionTransport::new(),
    )
    .unwrap();

    let info = host.displays()[0].info();
    let out = info.outputs[0];
    let period = out.mode.frame_period_ns().unwrap();
    assert_eq!(period, 16_666_667);
    assert!(info.capabilities.vblank);
    assert!(info.capabilities.released);
    assert!(info.capabilities.panel_power);
    assert_eq!(info.capabilities.max_scanouts, 2);

    let s1 = host.displays_mut()[0]
        .alloc_scanout(out.id, PixelFormat::Xrgb8888)
        .unwrap();
    let s2 = host.displays_mut()[0]
        .alloc_scanout(out.id, PixelFormat::Xrgb8888)
        .unwrap();
    let full = ScanoutRect::new(0, 0, 16, 16);

    let c1 = host.displays_mut()[0]
        .commit(out.id, s1.id, &[full])
        .unwrap();
    // Before period elapses, second commit is Busy and no events fire.
    assert_eq!(
        host.displays_mut()[0].commit(out.id, s2.id, &[full]),
        Err(DeviceError::Busy)
    );
    host.advance_now(MonoTime::from_nanos(period - 1));
    let mut events = Vec::new();
    assert_eq!(host.displays_mut()[0].take_events(&mut events), 0);

    // At exactly period, Completed and Vblank arrive.
    host.advance_now(MonoTime::from_nanos(period));
    let _ = host.displays_mut()[0].take_events(&mut events);
    assert!(events.iter().any(|e| matches!(
        e,
        DisplayEvent::Completed { commit, time, .. }
            if *commit == c1 && *time == MonoTime::from_nanos(period)
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        DisplayEvent::Vblank { output, time, .. }
            if *output == out.id && *time == MonoTime::from_nanos(period)
    )));
    events.clear();

    // Second commit on s2 releases s1 once completed.
    let c2 = host.displays_mut()[0]
        .commit(out.id, s2.id, &[full])
        .unwrap();
    host.advance_now(MonoTime::from_nanos(period * 2));
    let _ = host.displays_mut()[0].take_events(&mut events);
    assert!(
        events
            .iter()
            .any(|e| matches!(e, DisplayEvent::Completed { commit, .. } if *commit == c2))
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, DisplayEvent::Released { scanout, .. } if *scanout == s1.id))
    );
}

#[test]
fn all_v0_formats_convert_to_xrgb8888_with_pre_conversion_digest() {
    // Orange pixel: R=0xF0, G=0x80, B=0x10, A=0xFF.
    let cases: &[(PixelFormat, &[u8], [u8; 4])] = &[
        (
            PixelFormat::Xrgb8888,
            &[0x10, 0x80, 0xF0, 0x00],
            [0x10, 0x80, 0xF0, 0xFF],
        ),
        (
            PixelFormat::Rgba8Premul,
            &[0xF0, 0x80, 0x10, 0xFF],
            [0x10, 0x80, 0xF0, 0xFF],
        ),
        (
            PixelFormat::Argb8888Premul,
            &[0x10, 0x80, 0xF0, 0xFF],
            [0x10, 0x80, 0xF0, 0xFF],
        ),
        (
            PixelFormat::Rgb565,
            &0xEC02_u16.to_le_bytes(),
            [16, 130, 239, 0xFF],
        ),
    ];

    for &(fmt, raw_pixel, expected_xrgb) in cases {
        let cfg =
            NestedDisplayConfig::new(2, 1, 1).with_commit_timing(NestedCommitTiming::Immediate);
        let mut disp = NestedDisplayDevice::new(cfg, StandInWindow::new()).unwrap();
        let out_id = OutputId(0);
        let scanout = disp.alloc_scanout(out_id, fmt).unwrap();

        let mut raw_buf = Vec::new();
        raw_buf.extend_from_slice(raw_pixel);
        raw_buf.extend_from_slice(raw_pixel);
        let rect = ScanoutRect::new(0, 0, 2, 1);
        disp.write_scanout(scanout.id, rect, &raw_buf, scanout.stride)
            .unwrap();

        let expected_desc = BufferDesc::new(2, 1, scanout.stride, fmt).unwrap();
        let expected_pre_digest = PixelDigest::of(expected_desc, &raw_buf).unwrap();

        disp.commit(out_id, scanout.id, &[rect]).unwrap();

        // Digest recorded before conversion matches raw scanout format & bytes.
        assert_eq!(disp.committed_digest(out_id), Some(expected_pre_digest));

        // Window received converted Xrgb8888 bytes.
        let win_id = disp.window_id(out_id).unwrap();
        let frame = disp.window().last_frame(win_id).unwrap();
        let mut expected_presented = Vec::new();
        expected_presented.extend_from_slice(&expected_xrgb);
        expected_presented.extend_from_slice(&expected_xrgb);
        assert_eq!(frame.pixels, expected_presented);
    }
}

#[test]
fn panel_power_off_presents_black_and_on_restores_committed_frame() {
    let cfg = NestedDisplayConfig::new(2, 1, 1).with_commit_timing(NestedCommitTiming::Immediate);
    let mut disp = NestedDisplayDevice::new(cfg, StandInWindow::new()).unwrap();
    let out_id = OutputId(0);
    let win_id = disp.window_id(out_id).unwrap();
    let scanout = disp.alloc_scanout(out_id, PixelFormat::Xrgb8888).unwrap();

    let bright = [0x11, 0x22, 0x33, 0xFF, 0x44, 0x55, 0x66, 0xFF];
    let full = ScanoutRect::new(0, 0, 2, 1);
    disp.write_scanout(scanout.id, full, &bright, 8).unwrap();
    disp.commit(out_id, scanout.id, &[full]).unwrap();
    assert_eq!(disp.window().last_frame(win_id).unwrap().pixels, bright);

    // Power Off immediately presents opaque black.
    let black = [0x00, 0x00, 0x00, 0xFF, 0x00, 0x00, 0x00, 0xFF];
    disp.set_power(out_id, PanelPower::Off).unwrap();
    assert_eq!(disp.power_state(out_id), Some(PanelPower::Off));
    assert_eq!(disp.window().last_frame(win_id).unwrap().pixels, black);

    // Committing while Off still presents black while recording the raw digest.
    let green = [0x00, 0xFF, 0x00, 0xFF, 0x00, 0xFF, 0x00, 0xFF];
    disp.write_scanout(scanout.id, full, &green, 8).unwrap();
    disp.commit(out_id, scanout.id, &[full]).unwrap();
    assert_eq!(disp.window().last_frame(win_id).unwrap().pixels, black);
    let green_desc = BufferDesc::new(2, 1, 8, PixelFormat::Xrgb8888).unwrap();
    assert_eq!(
        disp.committed_digest(out_id),
        PixelDigest::of(green_desc, &green)
    );

    // Power On restores the committed scanout pixels.
    disp.set_power(out_id, PanelPower::On).unwrap();
    assert_eq!(disp.window().last_frame(win_id).unwrap().pixels, green);
}

#[test]
fn focus_lost_emits_dropped_and_server_loop_synthesizes_key_release() {
    let disp_cfg =
        NestedDisplayConfig::new(32, 32, 1).with_commit_timing(NestedCommitTiming::Immediate);
    let mut host = NestedServerHost::with_config(
        disp_cfg,
        StandInWindow::new(),
        DEFAULT_STOP_KEY,
        HeadlessSessionTransport::new(),
    )
    .unwrap();

    let cfg = ServerLoopConfig::default();
    let pt = PolicyTable::new(cfg.base_config.quotas).with_peer(
        PeerId(1),
        SessionRole::APPLICATION,
        None,
    );
    let mut server_loop =
        ServerLoop::new(cfg, pt, FullscreenPolicy::new(32, 32), &mut host).unwrap();

    // Connect a client, bind Seat + Keyboard, and map an AppView to receive focus.
    let conn = host.transport_mut().connect_client(PeerId(1));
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
        host.transport_mut()
            .client_send_call(conn, &frame, None)
            .unwrap();
    }
    server_loop.run_until_idle(&mut host, 32);
    while host.transport_mut().client_recv_reply(conn).is_some() {}
    while host.transport_mut().client_recv_event(conn).is_some() {}

    // Inject KeyA press + duplicate repeat + stray KeyB release through StandInWindow.
    let key_a = HidUsage::new(0x07, 0x04);
    let key_b = HidUsage::new(0x07, 0x05);
    host.advance_now(MonoTime::from_nanos(1_000));
    host.displays_mut()[0].window_mut().push_events(&[
        HostEvent::Key {
            usage: key_b,
            down: false,
            host_repeat: false,
        },
        HostEvent::Key {
            usage: key_a,
            down: true,
            host_repeat: false,
        },
        HostEvent::Key {
            usage: key_a,
            down: true,
            host_repeat: true,
        },
        HostEvent::Key {
            usage: key_a,
            down: true,
            host_repeat: false,
        },
    ]);
    let _ = host.poll_host_events();
    server_loop.run_until_idle(&mut host, 32);

    let mut press_events = Vec::new();
    while let Some(ev) = host.transport_mut().client_recv_event(conn) {
        if let Ok((_, Message::Event(Event::KeyboardKey { event: key, .. }))) =
            decode_with_interface(&ev, InterfaceId::Keyboard, 1, Direction::Event)
        {
            press_events.push(key);
        }
    }
    assert_eq!(press_events.len(), 1);
    assert_eq!(press_events[0].usage, key_a);
    assert_eq!(press_events[0].action, KeyAction::Press);
    assert!(!press_events[0].synthetic);

    // FocusLost must emit RecordBody::Dropped + PacketEnd and clear pressed set,
    // causing ServerLoop to synthesize a Release with synthetic == true.
    host.advance_now(MonoTime::from_nanos(2_000));
    host.displays_mut()[0]
        .window_mut()
        .push_event(HostEvent::FocusLost);
    let _ = host.poll_host_events();
    server_loop.run_until_idle(&mut host, 32);

    let mut release_events = Vec::new();
    while let Some(ev) = host.transport_mut().client_recv_event(conn) {
        if let Ok((_, Message::Event(Event::KeyboardKey { event: key, .. }))) =
            decode_with_interface(&ev, InterfaceId::Keyboard, 1, Direction::Event)
        {
            release_events.push(key);
        }
    }
    assert_eq!(release_events.len(), 1);
    assert_eq!(release_events[0].usage, key_a);
    assert_eq!(release_events[0].action, KeyAction::Release);
    assert!(release_events[0].synthetic);

    // After FocusGained, a fresh KeyA press still arrives normally.
    host.advance_now(MonoTime::from_nanos(3_000));
    host.displays_mut()[0].window_mut().push_events(&[
        HostEvent::FocusGained,
        HostEvent::Key {
            usage: key_a,
            down: true,
            host_repeat: false,
        },
    ]);
    let _ = host.poll_host_events();
    server_loop.run_until_idle(&mut host, 32);

    let mut after_regain = Vec::new();
    while let Some(ev) = host.transport_mut().client_recv_event(conn) {
        if let Ok((_, Message::Event(Event::KeyboardKey { event: key, .. }))) =
            decode_with_interface(&ev, InterfaceId::Keyboard, 1, Direction::Event)
        {
            after_regain.push(key);
        }
    }
    assert_eq!(after_regain.len(), 1);
    assert_eq!(after_regain[0].usage, key_a);
    assert_eq!(after_regain[0].action, KeyAction::Press);
    assert!(!after_regain[0].synthetic);
}

#[test]
fn close_requested_sets_shutdown_flag_and_closes_windows_cleanly() {
    let cfg = NestedDisplayConfig::new(32, 32, 2);
    let mut host = NestedServerHost::with_config(
        cfg,
        StandInWindow::new(),
        DEFAULT_STOP_KEY,
        HeadlessSessionTransport::new(),
    )
    .unwrap();

    // Preview disclaimer is enforced on opened window titles.
    let open_specs: Vec<_> = host.displays()[0]
        .window()
        .open_windows()
        .values()
        .collect();
    assert_eq!(open_specs.len(), 1);
    assert!(has_preview_disclaimer(open_specs[0].title()));
    assert_eq!(open_specs[0].physical_width(), 64);
    assert_eq!(open_specs[0].physical_height(), 64);

    assert!(!host.shutdown_requested());
    host.displays_mut()[0]
        .window_mut()
        .push_event(HostEvent::CloseRequested);
    let _ = host.wait(None);
    assert!(host.shutdown_requested());

    host.close_windows().unwrap();
    assert!(host.displays()[0].window().open_windows().is_empty());
    assert_eq!(host.displays()[0].window().closed_windows().len(), 1);
}

#[test]
fn enforces_output_bounds_disclaimer_and_propagates_window_errors() {
    // Reject title without preview disclaimer.
    let mut bad_title = NestedDisplayConfig::new(16, 16, 1);
    bad_title.outputs[0].title = "kosmo".to_string();
    assert_eq!(
        NestedDisplayDevice::new(bad_title, StandInWindow::new()).unwrap_err(),
        HostWindowError::InvalidSpec
    );

    // Reject 0 or > MAX_OUTPUTS outputs.
    let mut empty = NestedDisplayConfig::new(16, 16, 1);
    empty.outputs.clear();
    assert_eq!(
        NestedDisplayDevice::new(empty, StandInWindow::new()).unwrap_err(),
        HostWindowError::InvalidSpec
    );

    let mut too_many = NestedDisplayConfig::new(16, 16, 1);
    too_many.outputs = (0..=MAX_OUTPUTS)
        .map(|i| NestedOutputConfig::new(OutputId(u32::try_from(i).unwrap()), 16, 16, 1))
        .collect();
    assert_eq!(
        NestedDisplayDevice::new(too_many, StandInWindow::new()).unwrap_err(),
        HostWindowError::InvalidSpec
    );

    // Accept up to MAX_OUTPUTS outputs and propagate StandInWindow failures.
    let mut multi = NestedDisplayConfig::new(16, 16, 1);
    multi.outputs = (0..MAX_OUTPUTS)
        .map(|i| NestedOutputConfig::new(OutputId(u32::try_from(i).unwrap()), 16, 16, 1))
        .collect();
    let mut disp = NestedDisplayDevice::new(multi, StandInWindow::new()).unwrap();
    assert_eq!(disp.info().outputs.len(), MAX_OUTPUTS);
    assert_eq!(disp.window().open_windows().len(), MAX_OUTPUTS);

    let s = disp
        .alloc_scanout(OutputId(0), PixelFormat::Xrgb8888)
        .unwrap();
    disp.window_mut()
        .set_fail_present(Some(HostWindowError::BackendFailed));
    assert_eq!(
        disp.commit(OutputId(0), s.id, &[ScanoutRect::new(0, 0, 16, 16)]),
        Err(DeviceError::Failed)
    );
    disp.window_mut().set_fail_present(None);

    disp.window_mut()
        .set_fail_close(Some(HostWindowError::BackendFailed));
    assert_eq!(disp.close_windows(), Err(HostWindowError::BackendFailed));
    disp.window_mut().set_fail_close(None);
    disp.close_windows().unwrap();

    // Fail open propagates cleanly.
    let mut failing_win = StandInWindow::new();
    failing_win.set_fail_open(Some(HostWindowError::BackendFailed));
    assert_eq!(
        NestedDisplayDevice::new(NestedDisplayConfig::new(16, 16, 1), failing_win).unwrap_err(),
        HostWindowError::BackendFailed
    );

    // MAX_PRESSED cap verified on NestedInputDevice::query_state.
    let mut input = NestedInputDevice::default_keyboard();
    let t = MonoTime::from_nanos(10);
    for i in 0..(MAX_PRESSED + 5) {
        let usage = HidUsage::new(0x07, 0x04 + u16::try_from(i).unwrap());
        input.ingest_host_event(
            HostEvent::Key {
                usage,
                down: true,
                host_repeat: false,
            },
            t,
        );
    }
    let mut state = Vec::new();
    input.query_state(&mut state).unwrap();
    assert_eq!(state.len(), MAX_PRESSED);
}

#[test]
#[allow(
    clippy::unwrap_used,
    reason = "multi-window nested backend integration test"
)]
fn multi_window_stand_in_isolation_dynamic_add_remove_and_per_window_events() {
    // 1. Multi-window startup with 2 outputs -> 2 independent StandInWindow handles.
    let mut cfg = NestedDisplayConfig::new(48, 32, 1)
        .with_commit_timing(NestedCommitTiming::Immediate)
        .with_formats(
            PixelFormatSet::from_format(PixelFormat::Xrgb8888).with(PixelFormat::Rgba8Premul),
        );
    cfg.outputs
        .push(NestedOutputConfig::new(OutputId(1), 64, 48, 1));
    let disp = NestedDisplayDevice::new(cfg, StandInWindow::new()).unwrap();
    assert_eq!(disp.window().open_windows().len(), 2);
    let win0 = disp.window_id(OutputId(0)).unwrap();
    let win1 = disp.window_id(OutputId(1)).unwrap();
    assert_ne!(win0, win1);

    let mut loop_cfg = ServerLoopConfig::default().with_protocol_v2();
    loop_cfg.base_config.output_width = 48;
    loop_cfg.base_config.output_height = 32;
    let pt = PolicyTable::new(loop_cfg.base_config.quotas)
        .with_peer(PeerId(1), SessionRole::APPLICATION, None)
        .with_peer(PeerId(2), SessionRole::APPLICATION, None)
        .with_peer(PeerId(3), SessionRole::SHELL, None);

    let mut host = NestedServerHost::new(
        vec![disp],
        vec![NestedInputDevice::new(DEFAULT_STOP_KEY)],
        HeadlessSessionTransport::new(),
        HeadlessStopPort::new(4),
    );
    let mut server =
        ServerLoop::new(loop_cfg, pt, FullscreenPolicy::new(48, 32), &mut host).unwrap();
    assert_eq!(server.live_output_ids(), vec![0, 1]);

    // Connect two apps: app 1 on output 0 (red), app 2 on output 1 (green) -> independent PixelDigests.
    let c1 = host.transport_mut().connect_client(PeerId(1));
    let c2 = host.transport_mut().connect_client(PeerId(2));
    for (c, w, h, color) in [
        (c1, 48_u32, 32_u32, [220_u8, 30, 30, 255]),
        (c2, 64_u32, 48_u32, [30_u8, 220, 40, 255]),
    ] {
        host.transport_mut()
            .client_send_call(
                c,
                &encode_req(
                    ObjectId::SESSION,
                    Request::Hello {
                        queued_before: 0,
                        major: PROTOCOL_MAJOR,
                        session_version: 2,
                    },
                ),
                None,
            )
            .unwrap();
        host.transport_mut()
            .client_send_call(
                c,
                &encode_req(
                    ObjectId::SESSION,
                    Request::Bind {
                        queued_before: 0,
                        interface: InterfaceId::Output.number(),
                        new_id: oid(2),
                        version: 1,
                    },
                ),
                None,
            )
            .unwrap();
        host.transport_mut()
            .client_send_call(
                c,
                &encode_req(
                    ObjectId::SESSION,
                    Request::CreateSurface {
                        queued_before: 0,
                        new_id: oid(3),
                        version: 1,
                    },
                ),
                None,
            )
            .unwrap();
        host.transport_mut()
            .client_send_call(
                c,
                &encode_req(
                    ObjectId::SESSION,
                    Request::CreateAppView {
                        queued_before: 0,
                        new_id: oid(4),
                        version: 2,
                        surface: oid(3),
                    },
                ),
                None,
            )
            .unwrap();
        let bytes = color.repeat((w * h) as usize);
        host.transport_mut()
            .client_send_call(
                c,
                &encode_req(
                    ObjectId::SESSION,
                    Request::CreateBuffer {
                        queued_before: 0,
                        new_id: oid(5),
                        version: 1,
                        width: w,
                        height: h,
                        stride: w * 4,
                        format: PixelFormat::Rgba8Premul,
                    },
                ),
                Some(&bytes),
            )
            .unwrap();
    }
    server.run_until_idle(&mut host, 256);
    // Assign app 2's view (view_key 2) onto output 1 before committing.
    assert!(server.core_mut().assign_view_output(2, 1));
    for (c, w, h) in [(c1, 48_u32, 32_u32), (c2, 64_u32, 48_u32)] {
        let mut dmg = DamageRectList::new();
        dmg.push(RawDamageRect {
            x: 0,
            y: 0,
            width: w,
            height: h,
        })
        .unwrap();
        host.transport_mut()
            .client_send_queued(
                c,
                &encode_req(
                    oid(3),
                    Request::SurfaceCommit {
                        seq: 1,
                        buffer: oid(5),
                        damage: dmg,
                    },
                ),
            )
            .unwrap();
    }
    server.run_until_idle(&mut host, 256);

    let d0 = host.displays()[0].committed_digest(OutputId(0)).unwrap();
    let d1 = host.displays()[0].committed_digest(OutputId(1)).unwrap();
    assert_ne!(
        d0.sha256(),
        d1.sha256(),
        "multi-window outputs must stay isolated"
    );
    let f0 = host.displays()[0].window().last_frame(win0).unwrap();
    let f1 = host.displays()[0].window().last_frame(win1).unwrap();
    assert_eq!((f0.width, f0.height), (48, 32));
    assert_eq!((f1.width, f1.height), (64, 48));
    // Direct pixel isolation check (Xrgb8888 [B, G, R, 0xFF]): window 0 is red, window 1 is green,
    // and window 0 contains zero green pixels.
    let expected_red_xrgb = [30_u8, 30, 220, 0xFF];
    let expected_green_xrgb = [40_u8, 220, 30, 0xFF];
    assert!(
        f0.pixels
            .as_chunks::<4>()
            .0
            .iter()
            .all(|&px| px == expected_red_xrgb),
        "window 0 must hold only app 1 red pixels"
    );
    assert!(
        f1.pixels
            .as_chunks::<4>()
            .0
            .iter()
            .all(|&px| px == expected_green_xrgb),
        "window 1 must hold only app 2 green pixels"
    );
    assert!(!f0.pixels.as_chunks::<4>().0.contains(&expected_green_xrgb));

    // Shell cannot remove a device-backed secondary output via RemoveLogicalOutput -> InvalidArgument,
    // leaving StandInWindow and live outputs untouched.
    let shell_c = host.transport_mut().connect_client(PeerId(3));
    for req in [
        Request::Hello {
            queued_before: 0,
            major: PROTOCOL_MAJOR,
            session_version: 2,
        },
        Request::Bind {
            queued_before: 0,
            interface: InterfaceId::ShellManager.number(),
            new_id: oid(2),
            version: 2,
        },
    ] {
        host.transport_mut()
            .client_send_call(shell_c, &encode_req(ObjectId::SESSION, req), None)
            .unwrap();
    }
    server.run_until_idle(&mut host, 256);
    while host.transport_mut().client_recv_reply(shell_c).is_some() {}
    host.transport_mut()
        .client_send_call(
            shell_c,
            &encode_req(
                oid(2),
                Request::Shell(kosmo_proto::ShellRequest::RemoveLogicalOutput {
                    queued_before: 0,
                    output_id: 1,
                }),
            ),
            None,
        )
        .unwrap();
    server.run_until_idle(&mut host, 256);
    let rem_dev_reply = host
        .transport_mut()
        .client_recv_reply(shell_c)
        .expect("RemoveLogicalOutput reply");
    assert_eq!(
        decode_with_interface(&rem_dev_reply, InterfaceId::Session, 2, Direction::Event)
            .unwrap()
            .1,
        Message::Event(Event::Reply {
            status: kosmo_proto::ReplyStatus::Error(kosmo_proto::CallError::InvalidArgument),
            detail: 0,
        })
    );
    assert_eq!(host.displays()[0].window().open_windows().len(), 2);
    assert_eq!(server.live_output_ids(), vec![0, 1]);

    // Drain initial Output events from c1.
    while host.transport_mut().client_recv_event(c1).is_some() {}

    // 2. Dynamic add_output up to MAX_OUTPUTS=4, reject 5th without opening a 5th window.
    let win2 = host.displays_mut()[0]
        .add_output(NestedOutputConfig::new(OutputId(2), 48, 32, 1))
        .unwrap();
    let win3 = host.displays_mut()[0]
        .add_output(NestedOutputConfig::new(OutputId(3), 48, 32, 1))
        .unwrap();
    assert_ne!(win2, win3);
    assert_eq!(
        host.displays()[0].window().open_windows().len(),
        MAX_OUTPUTS
    );
    assert_eq!(
        host.displays_mut()[0].add_output(NestedOutputConfig::new(OutputId(4), 48, 32, 1)),
        Err(HostWindowError::InvalidSpec)
    );
    assert_eq!(
        host.displays()[0].window().open_windows().len(),
        MAX_OUTPUTS
    );
    server.run_until_idle(&mut host, 256);
    assert_eq!(server.live_output_ids(), vec![0, 1, 2, 3]);

    // 2b. 1-for-1 device output swap at MAX_OUTPUTS=4 in a single run_until_idle reconciles
    //     removal before addition and assigns strictly monotonic logical output ID 4.
    host.displays_mut()[0].remove_output(OutputId(3)).unwrap();
    let win4 = host.displays_mut()[0]
        .add_output(NestedOutputConfig::new(OutputId(4), 48, 32, 1))
        .unwrap();
    assert_ne!(win4, win3);
    server.run_until_idle(&mut host, 256);
    assert_eq!(server.live_output_ids(), vec![0, 1, 2, 4]);
    assert!(server.is_display_held(0));

    // 3. StandInWindow host events (FocusGained, FocusLost, CloseRequested) drain cleanly.
    host.displays_mut()[0]
        .window_mut()
        .push_event(HostEvent::FocusGained);
    host.displays_mut()[0]
        .window_mut()
        .push_event(HostEvent::FocusLost);
    host.displays_mut()[0]
        .window_mut()
        .push_event(HostEvent::CloseRequested);
    let mut host_evts = Vec::new();
    assert_eq!(
        host.displays_mut()[0].drain_window_events(&mut host_evts),
        3
    );
    assert_eq!(
        host_evts,
        vec![
            HostEvent::FocusGained,
            HostEvent::FocusLost,
            HostEvent::CloseRequested,
        ]
    );
    assert_eq!(
        host.displays()[0].window().open_windows().len(),
        MAX_OUTPUTS
    );

    // 4. Dynamic remove_output closes its StandInWindow, reconciles ServerLoop, migrates app 2 to output 0,
    //    and broadcasts OutputRemoved; removing the last remaining window is rejected cleanly.
    host.displays_mut()[0].remove_output(OutputId(4)).unwrap();
    host.displays_mut()[0].remove_output(OutputId(2)).unwrap();
    host.displays_mut()[0].remove_output(OutputId(1)).unwrap();
    assert_eq!(host.displays()[0].window().open_windows().len(), 1);
    assert_eq!(
        host.displays()[0].window().closed_windows(),
        &[win3, win4, win2, win1]
    );
    assert_eq!(
        host.displays_mut()[0].remove_output(OutputId(0)),
        Err(HostWindowError::InvalidSpec)
    );
    assert_eq!(host.displays()[0].window().open_windows().len(), 1);
    server.run_until_idle(&mut host, 256);

    assert_eq!(server.live_output_ids(), vec![0]);
    assert!(server.core().focus_holder().is_some());
    // App 2 (green, focused) migrated onto output 0, updating output 0's committed pixels from red to green.
    let d0_after = host.displays()[0].committed_digest(OutputId(0)).unwrap();
    assert_ne!(
        d0_after.sha256(),
        d0.sha256(),
        "migrated focused app must composite onto remaining output 0"
    );
    let mut saw_removed = false;
    while let Some(raw) = host.transport_mut().client_recv_event(c1) {
        if let Ok((_, Message::Event(Event::OutputRemoved { .. }))) =
            decode_with_interface(&raw, InterfaceId::Output, 1, Direction::Event)
        {
            saw_removed = true;
        }
    }
    assert!(
        saw_removed,
        "removing nested window must broadcast OutputRemoved"
    );

    // 5. Sole-output 1-for-1 primary replacement in one run_until_idle: add_output(OutputId(5)) +
    //    remove_output(OutputId(0)) promotes new logical output 5, migrates views, keeps display held,
    //    sends AppViewConfigureV2(64, 48) to focused app 2, and renders its committed green pixels
    //    onto promoted window 5.
    while host.transport_mut().client_recv_event(c2).is_some() {}
    let win5 = host.displays_mut()[0]
        .add_output(NestedOutputConfig::new(OutputId(5), 64, 48, 1))
        .unwrap();
    host.displays_mut()[0].remove_output(OutputId(0)).unwrap();
    server.run_until_idle(&mut host, 256);
    assert!(server.is_display_held(0));
    assert_eq!(server.live_output_ids(), vec![5]);
    assert_eq!(server.core().focus_holder().map(|k| k.get()), Some(2));
    let mut cfg_serial = None;
    while let Some(raw) = host.transport_mut().client_recv_event(c2) {
        if let Ok((
            obj_id,
            Message::Event(Event::AppViewConfigureV2 {
                width: 64,
                height: 48,
                serial,
            }),
        )) = decode_with_interface(&raw, InterfaceId::AppView, 2, Direction::Event)
            && obj_id == oid(4)
        {
            cfg_serial = Some(serial);
        }
    }
    let serial = cfg_serial.expect("focused app 2 must receive AppViewConfigureV2(64, 48)");
    host.transport_mut()
        .client_send_queued(
            c2,
            &encode_req(oid(4), Request::AppViewAckConfigure { serial }),
        )
        .unwrap();
    let mut dmg5 = DamageRectList::new();
    dmg5.push(RawDamageRect {
        x: 0,
        y: 0,
        width: 64,
        height: 48,
    })
    .unwrap();
    host.transport_mut()
        .client_send_queued(
            c2,
            &encode_req(
                oid(3),
                Request::SurfaceCommit {
                    seq: 2,
                    buffer: oid(5),
                    damage: dmg5,
                },
            ),
        )
        .unwrap();
    server.run_until_idle(&mut host, 256);
    let f5 = host.displays()[0].window().last_frame(win5).unwrap();
    assert_eq!((f5.width, f5.height), (64, 48));
    assert!(
        f5.pixels
            .as_chunks::<4>()
            .0
            .iter()
            .all(|&px| px == expected_green_xrgb),
        "sole-output 1-for-1 replacement must migrate focused app onto promoted window 5"
    );
}

const SEAT: u32 = 2;
const KEYBOARD: u32 = 3;
const SURFACE: u32 = 4;
const VIEW: u32 = 5;
const BUFFER: u32 = 6;
const CREDIT: u32 = 7;
/// The feedback object of commit `n` is this number plus `n`.
const FEEDBACK: u32 = 100;

/// A server on a stand-in window whose timing is that of the program, with one
/// client that has a focused view.
struct Preview {
    host: NestedServerHost<StandInWindow, HeadlessSessionTransport>,
    server: ServerLoop<FullscreenPolicy, HeadlessMemory>,
    conn: ConnId,
    /// The client's objects, with the version of each.
    table: ObjectTable,
    /// The version of the session, which the server chose.
    version: u32,
    /// How many commits the client has sent.
    commits: u32,
}

#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test client whose requests are all valid"
)]
impl Preview {
    const WIDTH: u32 = 32;
    const HEIGHT: u32 = 16;

    /// Starts a server with `config` and a client that knows the versions of the
    /// protocol up to `known`.
    fn new(config: ServerLoopConfig, known: u32) -> Self {
        let mut host = NestedServerHost::with_config(
            NestedDisplayConfig::new(Self::WIDTH, Self::HEIGHT, 1),
            StandInWindow::new(),
            DEFAULT_STOP_KEY,
            HeadlessSessionTransport::new(),
        )
        .unwrap();
        let policy_table = PolicyTable::new(config.base_config.quotas).with_peer(
            PeerId(1),
            SessionRole::APPLICATION,
            None,
        );
        let policy = FullscreenPolicy::new(Self::WIDTH, Self::HEIGHT);
        let server = ServerLoop::new(config, policy_table, policy, &mut host).unwrap();
        let conn = host.transport_mut().connect_client(PeerId(1));
        let mut preview = Self {
            host,
            server,
            conn,
            table: ObjectTable::with_session(known).unwrap(),
            version: 0,
            commits: 0,
        };
        let welcome = preview.call(
            ObjectId::SESSION,
            Request::Hello {
                queued_before: 0,
                major: PROTOCOL_MAJOR,
                session_version: known,
            },
            None,
        );
        let Event::Welcome {
            session_version: version,
            ..
        } = welcome
        else {
            panic!("no welcome: {welcome:?}");
        };
        preview.version = version;
        preview.table = ObjectTable::with_session(version).unwrap();
        let bind = Request::Bind {
            queued_before: 0,
            interface: InterfaceId::Seat.number(),
            new_id: oid(SEAT),
            version,
        };
        let seat = (SEAT, InterfaceId::Seat, version);
        preview.create(seat, ObjectId::SESSION, bind, None);
        let get_keyboard = Request::SeatGetKeyboard {
            queued_before: 0,
            new_id: oid(KEYBOARD),
            version,
        };
        let keyboard = (KEYBOARD, InterfaceId::Keyboard, version);
        preview.create(keyboard, oid(SEAT), get_keyboard, None);
        let create_surface = Request::CreateSurface {
            queued_before: 0,
            new_id: oid(SURFACE),
            version,
        };
        let surface = (SURFACE, InterfaceId::Surface, version);
        preview.create(surface, ObjectId::SESSION, create_surface, None);
        let create_view = Request::CreateAppView {
            queued_before: 0,
            new_id: oid(VIEW),
            version,
            surface: oid(SURFACE),
        };
        let view = (VIEW, InterfaceId::AppView, version);
        preview.create(view, ObjectId::SESSION, create_view, None);
        let _ = preview.events();
        preview
    }

    /// Sends a call and returns the answer.
    fn call(&mut self, target: ObjectId, request: Request, memory: Option<&[u8]>) -> Event {
        let frame = encode_req(target, request);
        let transport = self.host.transport_mut();
        transport
            .client_send_call(self.conn, &frame, memory)
            .unwrap();
        self.server.run_until_idle(&mut self.host, 32);
        let reply = self.host.transport_mut().client_recv_reply(self.conn);
        decode_event(&reply.expect("reply"), &self.table)
            .unwrap()
            .event
    }

    /// Sends the call that makes `object`, given with its interface and version.
    fn create(
        &mut self,
        object: (u32, InterfaceId, u32),
        target: ObjectId,
        request: Request,
        memory: Option<&[u8]>,
    ) {
        let reply = self.call(target, request, memory);
        let ok = Event::Reply {
            status: ReplyStatus::Ok,
            detail: 0,
        };
        assert_eq!(reply, ok, "{request:?}");
        let (id, interface, version) = object;
        self.table
            .insert_client(oid(id), interface, version)
            .unwrap();
    }

    /// Runs the server and takes the events that wait for the client.
    fn events(&mut self) -> Vec<Event> {
        self.server.run_until_idle(&mut self.host, 32);
        let mut events = Vec::new();
        while let Some(frame) = self.host.transport_mut().client_recv_event(self.conn) {
            let decoded = decode_event(&frame, &self.table).unwrap();
            if decoded.event.interface() == InterfaceId::PresentationFeedback {
                // The outcome of its commit ends a feedback object.
                self.table.remove(decoded.object);
            }
            events.push(decoded.event);
        }
        events
    }

    /// Makes the buffer of [`Self::commit`] and asks for frame credits.
    fn pace_frames(&mut self) {
        let create_buffer = Request::CreateBuffer {
            queued_before: 0,
            new_id: oid(BUFFER),
            version: 1,
            width: Self::WIDTH,
            height: Self::HEIGHT,
            stride: Self::WIDTH * 4,
            format: PixelFormat::Rgba8Premul,
        };
        let pixels = vec![0xFF; (Self::WIDTH * Self::HEIGHT * 4) as usize];
        let buffer = (BUFFER, InterfaceId::Buffer, 1);
        self.create(buffer, ObjectId::SESSION, create_buffer, Some(&pixels));
        let request_frame = Request::SurfaceRequestFrame {
            queued_before: 0,
            new_id: oid(CREDIT),
            version: 1,
        };
        let credit = (CREDIT, InterfaceId::FrameCredit, 1);
        self.create(credit, oid(SURFACE), request_frame, None);
    }

    /// Commits the buffer, with a feedback object and without an input that
    /// caused it, so that the commit costs a frame credit.
    fn commit(&mut self) {
        let queued_before = u64::from(self.commits);
        self.commits += 1;
        let commit_seq = u64::from(self.commits);
        let id = FEEDBACK + self.commits;
        let request_feedback = Request::SurfaceRequestFeedback {
            queued_before,
            new_id: oid(id),
            version: 1,
            commit_seq,
        };
        let feedback = (id, InterfaceId::PresentationFeedback, 1);
        self.create(feedback, oid(SURFACE), request_feedback, None);
        let whole = RawDamageRect {
            x: 0,
            y: 0,
            width: Self::WIDTH,
            height: Self::HEIGHT,
        };
        let mut damage = DamageRectList::new();
        damage.push(whole).unwrap();
        let commit = Request::SurfaceCommitV2 {
            seq: commit_seq,
            buffer: oid(BUFFER),
            damage,
            trace: 0,
        };
        self.host
            .transport_mut()
            .client_send_queued(self.conn, &encode_req(oid(SURFACE), commit))
            .unwrap();
        self.server.run_until_idle(&mut self.host, 32);
    }
}

/// Presses Up, Down, Page Up and Page Down in the window of a server with
/// `config` and returns what each of them means to a client that knows the
/// versions of the protocol up to `known`.
#[allow(
    clippy::unwrap_used,
    reason = "test helper with keys that have a usage"
)]
fn scroll_keys_at_a_client(config: ServerLoopConfig, known: u32) -> Vec<KeyMeaning> {
    let mut preview = Preview::new(config, known);
    let keys = [
        KeyCode::ArrowUp,
        KeyCode::ArrowDown,
        KeyCode::PageUp,
        KeyCode::PageDown,
    ];
    for key in keys {
        let usage = keycode_to_hid_usage(key).unwrap();
        for down in [true, false] {
            let window = preview.host.displays_mut()[0].window_mut();
            window.push_event(HostEvent::Key {
                usage,
                down,
                host_repeat: false,
            });
        }
    }
    let _ = preview.host.poll_host_events();
    let presses = preview.events().into_iter().filter_map(|event| {
        let (Event::KeyboardKey { event, .. } | Event::KeyboardKeyV2 { event, .. }) = event else {
            return None;
        };
        (event.action == KeyAction::Press).then_some(event.meaning)
    });
    presses.collect()
}

#[test]
fn the_program_keeps_the_meaning_of_the_scroll_keys() {
    let program = || server_loop_config(Epoch::new(1), Preview::WIDTH, Preview::HEIGHT);
    let scroll_keys = [
        NamedKey::UP,
        NamedKey::DOWN,
        NamedKey::PAGE_UP,
        NamedKey::PAGE_DOWN,
    ];
    assert_eq!(
        scroll_keys_at_a_client(program(), 2),
        scroll_keys.map(KeyMeaning::Named)
    );
    // Version 1 of the protocol has no names for these keys, whether it is the
    // server or the client that knows no other version.
    let nameless = [KeyMeaning::Char('\0'); 4];
    assert_eq!(
        scroll_keys_at_a_client(ServerLoopConfig::default(), 2),
        nameless
    );
    assert_eq!(scroll_keys_at_a_client(program(), 1), nameless);
}

/// The client commits once for each frame credit, as an animation does.
#[test]
fn every_refresh_gives_one_frame_credit_and_every_commit_is_presented() {
    const REFRESHES: u32 = 64;
    let config = server_loop_config(Epoch::new(1), Preview::WIDTH, Preview::HEIGHT);
    let mut preview = Preview::new(config, 2);
    assert_eq!(preview.version, 2);
    preview.pace_frames();
    let mode = preview.host.displays()[0].info().outputs[0].mode;
    let period = mode.frame_period_ns().unwrap();

    let mut presented = Vec::new();
    for refresh in 1..=REFRESHES + 1 {
        let now = MonoTime::from_nanos(u64::from(refresh) * period);
        preview.host.advance_now(now);
        let mut credits = 0;
        for event in preview.events() {
            match event {
                Event::FrameCredit { .. } => credits += 1,
                Event::PresentationPresented { commit_seq, .. } => presented.push(commit_seq),
                Event::PresentationDiscarded { commit_seq, .. } => {
                    panic!("commit {commit_seq} is discarded in refresh {refresh}")
                }
                _ => {}
            }
        }
        assert_eq!(credits, 1, "refresh {refresh}");
        if refresh <= REFRESHES {
            preview.commit();
        }
    }
    // A commit is presented one refresh after it.
    let commits: Vec<u64> = (1..=u64::from(REFRESHES)).collect();
    assert_eq!(presented, commits);
}
