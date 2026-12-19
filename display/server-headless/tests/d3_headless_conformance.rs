//! D3 headless backend conformance, subset profile, degraded behavior, and
//! ownership handover tests (`DP01`–`DP10`, `SB00`, `SB07`–`SB11`, `HO01`).

use kosmo_proto::{
    DamageRectList, Direction, Event, InterfaceId, MAX_FRAME, Message, ObjectId, PROTOCOL_MAJOR,
    RawDamageRect, Request, SessionRole, decode_with_interface, encode_message,
};
use kosmo_server::{
    DEFAULT_STOP_KEY, DeviceEpoch, DeviceError, DisplayCapabilities, DisplayDevice, DisplayEvent,
    DisplayMode, MAX_COMMIT_RECTS, OutputId, OutputInfo, PORT_CHECK_COUNT, PanelPower, PeerId,
    PolicyTable, ScanoutRect, ServerHost, ServerLoop, ServerLoopConfig, TransformSet,
    run_port_conformance,
};
use kosmo_server_headless::{
    CommitTimingMode, DisplayDeviceConfig, FullscreenPolicy, HeadlessConformanceDriver,
    HeadlessDisplayDevice, HeadlessServerHost, ServerRunner,
};
use kosmo_types::{HidUsage, InputRecord, KeyState, MonoTime, PixelFormat, RecordBody};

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

#[allow(
    clippy::unwrap_used,
    reason = "test setup helper establishing session and view"
)]
fn setup_client_with_view(
    runner: &mut ServerRunner<FullscreenPolicy>,
    peer: PeerId,
    width: u32,
    height: u32,
    format: PixelFormat,
    pixels: &[u8],
) -> kosmo_server::ConnId {
    let conn = runner.host_mut().transport_mut().connect_client(peer);
    let stride = width * format.bytes_per_pixel();
    for (frame, mem) in [
        (
            encode_req(
                ObjectId::SESSION,
                Request::Hello {
                    queued_before: 0,
                    major: PROTOCOL_MAJOR,
                    session_version: 1,
                },
            ),
            None,
        ),
        (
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
        ),
        (
            encode_req(
                oid(2),
                Request::SeatGetKeyboard {
                    queued_before: 0,
                    new_id: oid(3),
                    version: 1,
                },
            ),
            None,
        ),
        (
            encode_req(
                ObjectId::SESSION,
                Request::CreateSurface {
                    queued_before: 0,
                    new_id: oid(4),
                    version: 1,
                },
            ),
            None,
        ),
        (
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
        ),
        (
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
        ),
    ] {
        runner
            .host_mut()
            .transport_mut()
            .client_send_call(conn, &frame, mem)
            .unwrap();
    }
    runner.run_until_idle();
    while runner
        .host_mut()
        .transport_mut()
        .client_recv_reply(conn)
        .is_some()
    {}
    while runner
        .host_mut()
        .transport_mut()
        .client_recv_event(conn)
        .is_some()
    {}
    conn
}

#[test]
fn dp01_to_dp10_headless_port_conformance() {
    let mut driver = HeadlessConformanceDriver::new();
    let report = run_port_conformance(&mut driver);
    assert_eq!(report.len(), PORT_CHECK_COUNT);
    assert_eq!(report.case_count(), 20);
    assert_eq!(report.passed_checks(), 10);
    assert_eq!(report.passed_cases(), 20);
    assert!(
        report.all_passed(),
        "headless port conformance failures: {:?}",
        report.checks
    );
}

#[test]
fn sb00_subset_profile_required_items_1_to_6() {
    let mut disp = HeadlessDisplayDevice::new(
        DisplayDeviceConfig::subset(64, 48).with_commit_timing(CommitTimingMode::Deferred),
    );
    // 1. Output enumeration
    let info = disp.info();
    assert!(info.validate().is_ok());
    assert_eq!(info.capabilities, DisplayCapabilities::SUBSET_PROFILE);
    assert_eq!(info.outputs.len(), 1);
    let out = info.outputs[0];

    // 2. At least 1 scanout allocation
    let scanout = disp
        .alloc_scanout(out.id, PixelFormat::Rgba8Premul)
        .unwrap();
    assert_eq!(scanout.epoch, info.epoch);
    assert_eq!(
        disp.alloc_scanout(out.id, PixelFormat::Rgba8Premul),
        Err(DeviceError::Exhausted)
    );

    // 3. write_scanout
    let rect = ScanoutRect::new(0, 0, 4, 4);
    let src = [0xAA_u8; 4 * 4 * 4];
    disp.write_scanout(scanout.id, rect, &src, 4 * 4).unwrap();

    // 4. Commit with damage
    let commit = disp.commit(out.id, scanout.id, &[rect]).unwrap();

    // 5. Completed
    disp.set_clock(MonoTime::from_nanos(1_000));
    assert_eq!(disp.complete_commit(out.id, Some(commit)), Some(commit));
    let mut events = Vec::new();
    let taken = disp.take_events(&mut events);
    assert_eq!(taken, 1);
    assert_eq!(
        events,
        vec![DisplayEvent::completed(commit, MonoTime::from_nanos(1_000))]
    );

    // 6. HolderLost / EpochChanged
    disp.trigger_holder_lost();
    assert_eq!(
        disp.write_scanout(scanout.id, rect, &src, 4 * 4),
        Err(DeviceError::NotHolder)
    );
    events.clear();
    let _ = disp.take_events(&mut events);
    assert_eq!(events, vec![DisplayEvent::holder_lost()]);

    let next_epoch = DeviceEpoch::new(2).unwrap();
    disp.trigger_epoch_changed(next_epoch, None);
    events.clear();
    let _ = disp.take_events(&mut events);
    assert_eq!(events, vec![DisplayEvent::epoch_changed(next_epoch)]);
    assert_eq!(
        disp.write_scanout(scanout.id, rect, &src, 4 * 4),
        Err(DeviceError::StaleHandle)
    );
    let new_scanout = disp
        .alloc_scanout(out.id, PixelFormat::Rgba8Premul)
        .unwrap();
    assert_eq!(new_scanout.epoch, next_epoch);
}

#[test]
fn sb07_to_sb11_subset_degraded_behaviors() {
    // SB07 (!vblank), SB08 (!released), SB09 (max_scanouts == 1),
    // SB10 (!panel_power), SB11 (TransformSet::IDENTITY)
    let disp_cfg =
        DisplayDeviceConfig::subset(32, 32).with_commit_timing(CommitTimingMode::Deferred);
    assert_eq!(disp_cfg.capabilities, DisplayCapabilities::SUBSET_PROFILE);
    assert_eq!(disp_cfg.outputs[0].transforms, TransformSet::IDENTITY);

    let mut host = HeadlessServerHost::with_display_config(disp_cfg, DEFAULT_STOP_KEY);
    let cfg = ServerLoopConfig::default();
    let pt = PolicyTable::new(cfg.base_config.quotas).with_peer(
        PeerId(1),
        SessionRole::APPLICATION,
        None,
    );
    let mut server_loop =
        ServerLoop::new(cfg, pt, FullscreenPolicy::new(32, 32), &mut host).unwrap();

    // SB09: max_scanouts == 1 allocates exactly 1 scanout
    assert_eq!(host.displays()[0].allocated_scanout_count(OutputId(0)), 1);

    // SB10: panel_power == false -> set_output_power never calls DisplayDevice::set_power
    assert!(
        server_loop
            .set_output_power(host.displays_mut(), 0, PanelPower::Off)
            .is_ok()
    );
    assert_eq!(host.displays()[0].set_power_call_count(), 0);

    // Connect a client, attach view (triggers frame 1 commit)
    let conn = host.transport_mut().connect_client(PeerId(1));
    let stride = 32 * 4;
    let pixels = [12_u8, 34, 56, 255].repeat(32 * 32);
    for (frame, mem) in [
        (
            encode_req(
                ObjectId::SESSION,
                Request::Hello {
                    queued_before: 0,
                    major: PROTOCOL_MAJOR,
                    session_version: 1,
                },
            ),
            None,
        ),
        (
            encode_req(
                ObjectId::SESSION,
                Request::CreateSurface {
                    queued_before: 0,
                    new_id: oid(2),
                    version: 1,
                },
            ),
            None,
        ),
        (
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
        ),
        (
            encode_req(
                ObjectId::SESSION,
                Request::CreateBuffer {
                    queued_before: 0,
                    new_id: oid(4),
                    version: 1,
                    width: 32,
                    height: 32,
                    stride,
                    format: PixelFormat::Rgba8Premul,
                },
            ),
            Some(pixels.as_slice()),
        ),
    ] {
        host.transport_mut()
            .client_send_call(conn, &frame, mem)
            .unwrap();
    }
    server_loop.run_until_idle(&mut host, 32);
    assert_eq!(host.displays()[0].commit_call_count(), 1);
    let c1 = host.displays()[0].in_flight_commit(OutputId(0)).unwrap();

    // Commit client buffer while frame 1 is still in flight -> SB09 must serialize
    // (copy completes, but write_scanout/commit do NOT run while commit is in flight)
    let mut dmg = DamageRectList::new();
    dmg.push(RawDamageRect {
        x: 0,
        y: 0,
        width: 32,
        height: 32,
    })
    .unwrap();
    host.transport_mut()
        .client_send_queued(
            conn,
            &encode_req(
                oid(2),
                Request::SurfaceCommit {
                    seq: 1,
                    buffer: oid(4),
                    damage: dmg,
                },
            ),
        )
        .unwrap();
    let writes_before = host.displays()[0].write_scanout_call_count();
    server_loop.run_until_idle(&mut host, 32);
    assert_eq!(host.displays()[0].write_scanout_call_count(), writes_before);
    assert_eq!(host.displays()[0].commit_call_count(), 1);

    // SB07 + SB08: complete commit 1 with NO Vblank and NO Released events ->
    // frame budget T = round(10^12 / 60_000) = 16_666_667 ns, and frame 2 advances & commits!
    assert_eq!(
        server_loop.output_frame_state(0).unwrap().period_ns(),
        16_666_667
    );
    host.advance_now(MonoTime::from_nanos(1_000));
    assert_eq!(
        host.displays_mut()[0].complete_commit(OutputId(0), Some(c1)),
        Some(c1)
    );
    server_loop.run_until_idle(&mut host, 32);
    assert_eq!(host.displays()[0].commit_call_count(), 2);
    assert!(host.displays()[0].write_scanout_call_count() > writes_before);
    assert_eq!(host.displays()[0].set_power_call_count(), 0);

    // SB08 with max_scanouts == 2 and released == false:
    // n-th Completed releases (n-1)-th scanout buffer with 0 Released events.
    let caps_two = DisplayCapabilities {
        vblank: false,
        released: false,
        max_scanouts: 2,
        panel_power: false,
    };
    let mut host2 = HeadlessServerHost::with_display_config(
        DisplayDeviceConfig::new(32, 32)
            .with_capabilities(caps_two)
            .with_commit_timing(CommitTimingMode::Deferred),
        DEFAULT_STOP_KEY,
    );
    let cfg2 = ServerLoopConfig::default();
    let pt2 = PolicyTable::new(cfg2.base_config.quotas).with_peer(
        PeerId(1),
        SessionRole::APPLICATION,
        None,
    );
    let mut loop2 = ServerLoop::new(cfg2, pt2, FullscreenPolicy::new(32, 32), &mut host2).unwrap();
    let conn2 = host2.transport_mut().connect_client(PeerId(1));
    for (frame, mem) in [
        (
            encode_req(
                ObjectId::SESSION,
                Request::Hello {
                    queued_before: 0,
                    major: PROTOCOL_MAJOR,
                    session_version: 1,
                },
            ),
            None,
        ),
        (
            encode_req(
                ObjectId::SESSION,
                Request::CreateSurface {
                    queued_before: 0,
                    new_id: oid(2),
                    version: 1,
                },
            ),
            None,
        ),
        (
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
        ),
        (
            encode_req(
                ObjectId::SESSION,
                Request::CreateBuffer {
                    queued_before: 0,
                    new_id: oid(4),
                    version: 1,
                    width: 32,
                    height: 32,
                    stride,
                    format: PixelFormat::Rgba8Premul,
                },
            ),
            Some(pixels.as_slice()),
        ),
    ] {
        host2
            .transport_mut()
            .client_send_call(conn2, &frame, mem)
            .unwrap();
    }
    loop2.run_until_idle(&mut host2, 32);
    let first = host2.displays()[0].in_flight_commit(OutputId(0)).unwrap();
    host2.displays_mut()[0].complete_commit(OutputId(0), Some(first));
    loop2.run_until_idle(&mut host2, 32);

    for seq in 1..=3_u64 {
        host2
            .transport_mut()
            .client_send_queued(
                conn2,
                &encode_req(
                    oid(2),
                    Request::SurfaceCommit {
                        seq,
                        buffer: oid(4),
                        damage: dmg,
                    },
                ),
            )
            .unwrap();
        loop2.run_until_idle(&mut host2, 32);
        while host2.transport_mut().client_recv_event(conn2).is_some() {}
        let cid = host2.displays()[0].in_flight_commit(OutputId(0)).unwrap();
        host2.displays_mut()[0].complete_commit(OutputId(0), Some(cid));
        loop2.run_until_idle(&mut host2, 32);
    }
    assert_eq!(host2.displays()[0].commit_call_count(), 4);
    assert_eq!(host2.displays()[0].set_power_call_count(), 0);

    // SB11: Identity-only hardware transform still composites cleanly on software Identity path
    assert_eq!(
        host2.displays()[0].info().outputs[0].transforms,
        TransformSet::IDENTITY
    );
    assert!(host2.displays()[0].committed_scanout(OutputId(0)).is_some());
}

#[test]
fn ho01_minimal_recovery_handover() {
    let disp_cfg = DisplayDeviceConfig::new(64, 48).with_commit_timing(CommitTimingMode::Immediate);
    let host = HeadlessServerHost::with_display_config(disp_cfg, DEFAULT_STOP_KEY);
    let cfg = ServerLoopConfig::default();
    let pt = PolicyTable::new(cfg.base_config.quotas).with_peer(
        PeerId(1),
        SessionRole::APPLICATION,
        None,
    );
    let mut runner = ServerRunner::new(cfg, pt, FullscreenPolicy::new(64, 48), host).unwrap();

    let pixels = [90_u8, 120, 210, 255].repeat(64 * 48);
    let conn = setup_client_with_view(
        &mut runner,
        PeerId(1),
        64,
        48,
        PixelFormat::Rgba8Premul,
        &pixels,
    );

    let focus_gen_before = runner.server_loop().core().focus_generation();
    let server_epoch_before = runner.server_loop().core().focus().epoch();

    // Trigger HolderLost: server halts compositing/writing/committing immediately,
    // never retries NotHolder, while clients, input, and stop port keep running.
    runner.host_mut().displays_mut()[0].trigger_holder_lost();
    let writes_at_loss = runner.host().displays()[0].write_scanout_call_count();
    let commits_at_loss = runner.host().displays()[0].commit_call_count();

    let mut dmg = DamageRectList::new();
    dmg.push(RawDamageRect {
        x: 0,
        y: 0,
        width: 16,
        height: 16,
    })
    .unwrap();
    runner
        .host_mut()
        .transport_mut()
        .client_send_queued(
            conn,
            &encode_req(
                oid(4),
                Request::SurfaceCommit {
                    seq: 1,
                    buffer: oid(6),
                    damage: dmg,
                },
            ),
        )
        .unwrap();
    runner.inject_record(
        0,
        InputRecord {
            time: MonoTime::from_nanos(200),
            body: RecordBody::Key {
                usage: DEFAULT_STOP_KEY,
                state: KeyState::Press,
            },
        },
    );
    runner.inject_record(
        0,
        InputRecord {
            time: MonoTime::from_nanos(201),
            body: RecordBody::Key {
                usage: HidUsage::new(0x07, 0x04),
                state: KeyState::Press,
            },
        },
    );
    runner.inject_record(
        0,
        InputRecord {
            time: MonoTime::from_nanos(201),
            body: RecordBody::PacketEnd,
        },
    );
    runner.run_until_idle();

    assert!(!runner.server_loop().is_display_held(0));
    assert_eq!(
        runner.host().displays()[0].write_scanout_call_count(),
        writes_at_loss
    );
    assert_eq!(
        runner.host().displays()[0].commit_call_count(),
        commits_at_loss
    );
    assert_eq!(runner.host().displays()[0].not_holder_error_count(), 0);
    assert_eq!(runner.host().stop_port().requests().len(), 1);

    let mut got_key = false;
    let mut got_released = false;
    while let Some(ev) = runner.host_mut().transport_mut().client_recv_event(conn) {
        if decode_with_interface(&ev, InterfaceId::Keyboard, 1, Direction::Event)
            .is_ok_and(|(_, m)| matches!(m, Message::Event(Event::KeyboardKey { .. })))
        {
            got_key = true;
        }
        if decode_with_interface(&ev, InterfaceId::Buffer, 1, Direction::Event)
            .is_ok_and(|(_, m)| matches!(m, Message::Event(Event::BufferReleased { .. })))
        {
            got_released = true;
        }
    }
    assert!(got_key);
    assert!(got_released);

    // Trigger EpochChanged: server re-reads info(), reallocates scanouts,
    // full-frame composites + commits whole output damage; server Epoch & FocusGen unchanged.
    let new_epoch = DeviceEpoch::new(2).unwrap();
    let commits_before_recovery = runner.host().displays()[0].commit_history().len();
    runner.host_mut().displays_mut()[0].trigger_epoch_changed(new_epoch, None);
    runner.run_until_idle();

    assert!(runner.server_loop().is_display_held(0));
    assert_eq!(runner.server_loop().display_epoch(0), Some(new_epoch));
    let history = runner.host().displays()[0].commit_history();
    assert_eq!(history.len(), commits_before_recovery + 1);
    let (_, scan_id, ref committed_damage, _) = history[history.len() - 1];
    assert_eq!(
        committed_damage.as_slice(),
        &[ScanoutRect::new(0, 0, 64, 48)]
    );
    let (scan_info, _) = runner.host().displays()[0]
        .committed_scanout(OutputId(0))
        .unwrap();
    assert_eq!(scan_info.id, scan_id);
    assert_eq!(scan_info.epoch, new_epoch);
    assert!(committed_damage.len() <= MAX_COMMIT_RECTS);
    assert_eq!(
        runner.server_loop().core().focus_generation(),
        focus_gen_before
    );
    assert_eq!(
        runner.server_loop().core().focus().epoch(),
        server_epoch_before
    );

    // Verify DisplayMode / OutputInfo contract stays valid
    let _: DisplayMode = runner.host().displays()[0].info().outputs[0].mode;
    let _: OutputInfo = runner.host().displays()[0].info().outputs[0];
}

#[test]
#[allow(clippy::unwrap_used, reason = "headless multi-output integration test")]
fn headless_virtual_outputs_multi_output_and_shell_managed_logical_outputs() {
    use kosmo_proto::{OutputTransform, ReplyStatus, ServerConfig, ShellRequest};
    use kosmo_server::{DEFAULT_TRUSTED_BAR_HEIGHT, MAX_OUTPUTS, PixelFormatSet};
    use kosmo_types::Epoch;

    // Start with 2 static virtual outputs on HeadlessDisplayDevice.
    let mut display_cfg = DisplayDeviceConfig::new(128, 96);
    display_cfg.outputs.push(OutputInfo {
        id: OutputId(1),
        mode: DisplayMode {
            width: 160,
            height: 96,
            refresh_mhz: 60_000,
        },
        formats: PixelFormatSet::from_format(PixelFormat::Rgba8Premul),
        transforms: TransformSet::IDENTITY,
    });
    let host = HeadlessServerHost::with_display_config(display_cfg, DEFAULT_STOP_KEY);

    let mut cfg = ServerLoopConfig::default().with_trusted_bar_height(DEFAULT_TRUSTED_BAR_HEIGHT);
    cfg.base_config = ServerConfig::v0_v2(Epoch::new(1));
    cfg.base_config.output_width = 128;
    cfg.base_config.output_height = 96;
    let pt = PolicyTable::new(cfg.base_config.quotas)
        .with_peer(PeerId(1), SessionRole::SHELL, None)
        .with_peer(PeerId(2), SessionRole::APPLICATION, None)
        .with_peer(PeerId(3), SessionRole::APPLICATION, None);
    let policy =
        FullscreenPolicy::new(128, 96).with_trusted_reserved_height(DEFAULT_TRUSTED_BAR_HEIGHT);
    let mut runner = ServerRunner::new(cfg, pt, policy, host).unwrap();
    runner.run_until_idle();

    // Both initial headless virtual outputs have scanouts, distinct dimensions, and independent pixel composition.
    assert_eq!(runner.server_loop().live_output_ids(), vec![0, 1]);
    let d0_blank = runner
        .pixel_digest(0, OutputId(0))
        .expect("output 0 digest");
    let d1_blank = runner
        .pixel_digest(0, OutputId(1))
        .expect("output 1 digest");
    assert_eq!(
        (d0_blank.desc().width(), d0_blank.desc().height()),
        (128, 96)
    );
    assert_eq!(
        (d1_blank.desc().width(), d1_blank.desc().height()),
        (160, 96)
    );
    let s0 = runner
        .strip_pixel_digest(0, OutputId(0), DEFAULT_TRUSTED_BAR_HEIGHT)
        .expect("output 0 trusted strip");
    let s1 = runner
        .strip_pixel_digest(0, OutputId(1), DEFAULT_TRUSTED_BAR_HEIGHT)
        .expect("output 1 trusted strip");
    assert_eq!(s0.desc().height(), DEFAULT_TRUSTED_BAR_HEIGHT);
    assert_eq!(s1.desc().height(), DEFAULT_TRUSTED_BAR_HEIGHT);

    // Connect Shell v2 (ShellManager + Output) and two Applications (app_conn on output 0 red, app2 on output 1 blue).
    let shell_conn = runner.host_mut().transport_mut().connect_client(PeerId(1));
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
        Request::Bind {
            queued_before: 0,
            interface: InterfaceId::Output.number(),
            new_id: oid(3),
            version: 1,
        },
    ] {
        runner
            .host_mut()
            .transport_mut()
            .client_send_call(shell_conn, &encode_req(ObjectId::SESSION, req), None)
            .unwrap();
    }
    let app_conn = runner.host_mut().transport_mut().connect_client(PeerId(2));
    let app2_conn = runner.host_mut().transport_mut().connect_client(PeerId(3));
    let red_px = [220_u8, 30, 30, 255];
    let blue_px = [30_u8, 40, 220, 255];
    for (conn, w, h, color) in [
        (app_conn, 128_u32, 72_u32, red_px),
        (app2_conn, 160_u32, 72_u32, blue_px),
    ] {
        let buf_bytes = color.repeat((w * h) as usize);
        for (req, mem) in [
            (
                Request::Hello {
                    queued_before: 0,
                    major: PROTOCOL_MAJOR,
                    session_version: 2,
                },
                None,
            ),
            (
                Request::Bind {
                    queued_before: 0,
                    interface: InterfaceId::Output.number(),
                    new_id: oid(2),
                    version: 1,
                },
                None,
            ),
            (
                Request::CreateSurface {
                    queued_before: 0,
                    new_id: oid(3),
                    version: 1,
                },
                None,
            ),
            (
                Request::CreateAppView {
                    queued_before: 0,
                    new_id: oid(4),
                    version: 2,
                    surface: oid(3),
                },
                None,
            ),
            (
                Request::CreateBuffer {
                    queued_before: 0,
                    new_id: oid(5),
                    version: 1,
                    width: w,
                    height: h,
                    stride: w * 4,
                    format: PixelFormat::Rgba8Premul,
                },
                Some(buf_bytes.as_slice()),
            ),
        ] {
            runner
                .host_mut()
                .transport_mut()
                .client_send_call(conn, &encode_req(ObjectId::SESSION, req), mem)
                .unwrap();
        }
    }
    runner.run_until_idle();
    // Place app2's view (view_key 2) onto output 1 and commit both surfaces.
    assert!(runner.server_loop_mut().core_mut().assign_view_output(2, 1));
    for (conn, w, h) in [(app_conn, 128_u32, 72_u32), (app2_conn, 160_u32, 72_u32)] {
        let mut dmg = DamageRectList::new();
        dmg.push(RawDamageRect {
            x: 0,
            y: 0,
            width: w,
            height: h,
        })
        .unwrap();
        runner
            .host_mut()
            .transport_mut()
            .client_send_queued(
                conn,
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
    runner.run_until_idle();
    let d0_painted = runner
        .pixel_digest(0, OutputId(0))
        .expect("output 0 painted digest");
    let d1_painted = runner
        .pixel_digest(0, OutputId(1))
        .expect("output 1 painted digest");
    assert_ne!(d0_painted.sha256(), d0_blank.sha256());
    assert_ne!(d1_painted.sha256(), d1_blank.sha256());
    let (_, scan0) = runner.host().displays()[0]
        .committed_scanout(OutputId(0))
        .unwrap();
    let (_, scan1) = runner.host().displays()[0]
        .committed_scanout(OutputId(1))
        .unwrap();
    let safe0 = &scan0[(DEFAULT_TRUSTED_BAR_HEIGHT as usize * 128 * 4)..];
    let safe1 = &scan1[(DEFAULT_TRUSTED_BAR_HEIGHT as usize * 160 * 4)..];
    assert!(safe0.as_chunks::<4>().0.iter().all(|&px| px == red_px));
    assert!(safe1.as_chunks::<4>().0.iter().all(|&px| px == blue_px));
    assert!(!safe0.as_chunks::<4>().0.contains(&blue_px));
    assert!(!safe1.as_chunks::<4>().0.contains(&red_px));
    while runner
        .host_mut()
        .transport_mut()
        .client_recv_reply(app2_conn)
        .is_some()
    {}
    while runner
        .host_mut()
        .transport_mut()
        .client_recv_event(app2_conn)
        .is_some()
    {}
    while runner
        .host_mut()
        .transport_mut()
        .client_recv_reply(shell_conn)
        .is_some()
    {}
    while runner
        .host_mut()
        .transport_mut()
        .client_recv_event(shell_conn)
        .is_some()
    {}
    while runner
        .host_mut()
        .transport_mut()
        .client_recv_reply(app_conn)
        .is_some()
    {}
    while runner
        .host_mut()
        .transport_mut()
        .client_recv_event(app_conn)
        .is_some()
    {}

    // Dynamically add a 3rd virtual output via HeadlessDisplayDevice -> EpochChanged reconciles.
    let ep2 = runner.host_mut().displays_mut()[0]
        .add_virtual_output(OutputInfo {
            id: OutputId(2),
            mode: DisplayMode {
                width: 96,
                height: 64,
                refresh_mhz: 60_000,
            },
            formats: PixelFormatSet::from_format(PixelFormat::Rgba8Premul),
            transforms: TransformSet::IDENTITY,
        })
        .unwrap();
    assert_eq!(ep2.get(), 2);
    runner.run_until_idle();
    assert_eq!(runner.server_loop().live_output_ids(), vec![0, 1, 2]);
    let d2 = runner
        .pixel_digest(0, OutputId(2))
        .expect("output 2 digest");
    assert_eq!((d2.desc().width(), d2.desc().height()), (96, 64));

    // Shell adds a 4th virtual logical output (reaching MAX_OUTPUTS = 4) with Rotate90 + 1.5x scale.
    runner
        .host_mut()
        .transport_mut()
        .client_send_call(
            shell_conn,
            &encode_req(
                oid(2),
                Request::Shell(ShellRequest::AddLogicalOutput {
                    queued_before: 0,
                    x: 400,
                    y: 0,
                    width: 80,
                    height: 48,
                    transform: OutputTransform::Rotate90,
                    scale_num: 3,
                    scale_den: 2,
                }),
            ),
            None,
        )
        .unwrap();
    runner.run_until_idle();
    let reply = runner
        .host_mut()
        .transport_mut()
        .client_recv_reply(shell_conn)
        .expect("AddLogicalOutput reply");
    let (_, msg) =
        decode_with_interface(&reply, InterfaceId::Session, 2, Direction::Event).unwrap();
    assert_eq!(
        msg,
        Message::Event(Event::Reply {
            status: ReplyStatus::Ok,
            detail: 3,
        })
    );
    assert_eq!(runner.server_loop().live_output_ids().len(), MAX_OUTPUTS);

    // ServerRunner reads back server-hosted virtual logical output 3 with transformed+scaled dimensions:
    // 80x48 @ 3/2 = 120x72, rotated 90 degrees -> 72x120!
    let d3 = runner
        .pixel_digest(0, OutputId(3))
        .expect("virtual output 3 digest");
    assert_eq!((d3.desc().width(), d3.desc().height()), (72, 120));
    let s3 = runner
        .strip_pixel_digest(0, OutputId(3), DEFAULT_TRUSTED_BAR_HEIGHT)
        .expect("virtual output 3 strip digest");
    assert_eq!(
        (s3.desc().width(), s3.desc().height()),
        (72, DEFAULT_TRUSTED_BAR_HEIGHT)
    );
    // Pre-transform logical trusted strip bytes on virtual output 3 must match standalone
    // TrustedPresentation::render_output(draw_plan_for(3)) byte-for-byte.
    let (logical_s3_desc, logical_s3_bytes) = runner
        .server_loop()
        .read_back_output_strip(3)
        .expect("virtual output 3 logical trusted strip");
    assert_eq!(
        (logical_s3_desc.width(), logical_s3_desc.height()),
        (80, DEFAULT_TRUSTED_BAR_HEIGHT)
    );
    let ref_tp = kosmo_server::TrustedPresentation::new().expect("reference TrustedPresentation");
    let full_plan = runner.server_loop().core().indicator().draw_plan();
    let plan3 = full_plan
        .outputs
        .iter()
        .find(|p| p.output.get() == 3)
        .expect("output 3 draw plan");
    let mut expected_fb =
        kosmo_compositor::FrameBuffer::new_opaque_black(80, 48).expect("expected fb");
    let report = ref_tp.render_output(plan3, &mut expected_fb);
    assert!(report.pixels_written > 0);
    assert_eq!(report.reserved, plan3.reserved);
    let expected_strip_len =
        (logical_s3_desc.height() as usize) * (logical_s3_desc.stride() as usize);
    assert_eq!(
        logical_s3_bytes.as_slice(),
        &expected_fb.bytes()[..expected_strip_len],
        "virtual output 3 logical trusted strip must match standalone TrustedPresentation byte-for-byte"
    );

    // Mixed capacity bound: 3 device outputs (0,1,2) + 1 virtual logical output (3) = MAX_OUTPUTS (4).
    // Adding a 4th device output (5th total) must NOT unhold display 0: excess device output is
    // cleanly ignored, live_output_ids stay [0,1,2,3], and output 0 keeps committing frames.
    // Also verify device-side 5th output on HeadlessDisplayDevice returns DeviceError::Exhausted.
    let commits_out0_before_excess = runner.host().displays()[0]
        .commit_history()
        .iter()
        .filter(|(out, _, _, _)| *out == OutputId(0))
        .count();
    let _ = runner.host_mut().displays_mut()[0]
        .add_virtual_output(OutputInfo {
            id: OutputId(3),
            mode: DisplayMode {
                width: 64,
                height: 48,
                refresh_mhz: 60_000,
            },
            formats: PixelFormatSet::from_format(PixelFormat::Rgba8Premul),
            transforms: TransformSet::IDENTITY,
        })
        .unwrap();
    assert_eq!(
        runner.host_mut().displays_mut()[0].add_virtual_output(OutputInfo {
            id: OutputId(4),
            mode: DisplayMode {
                width: 64,
                height: 48,
                refresh_mhz: 60_000,
            },
            formats: PixelFormatSet::from_format(PixelFormat::Rgba8Premul),
            transforms: TransformSet::IDENTITY,
        }),
        Err(DeviceError::Exhausted)
    );
    runner.run_until_idle();
    assert!(
        runner.server_loop().is_display_held(0),
        "excess device output beyond MAX_OUTPUTS must not unhold display 0"
    );
    assert_eq!(runner.server_loop().live_output_ids(), vec![0, 1, 2, 3]);
    let commits_out0_after_excess = runner.host().displays()[0]
        .commit_history()
        .iter()
        .filter(|(out, _, _, _)| *out == OutputId(0))
        .count();
    assert!(
        commits_out0_after_excess > commits_out0_before_excess,
        "output 0 must keep committing frames after excess device output EpochChanged"
    );
    // Clean up the ignored 4th device slot before continuing teardown checks.
    let _ = runner.host_mut().displays_mut()[0]
        .remove_virtual_output(OutputId(3))
        .unwrap();
    runner.run_until_idle();
    assert_eq!(runner.server_loop().live_output_ids(), vec![0, 1, 2, 3]);

    // App subscribed to Output received Geometry + ModeChanged + Done events for outputs 2 and 3.
    let mut app_output_events = Vec::new();
    while let Some(ev) = runner
        .host_mut()
        .transport_mut()
        .client_recv_event(app_conn)
    {
        if let Ok((_, Message::Event(e))) =
            decode_with_interface(&ev, InterfaceId::Output, 1, Direction::Event)
        {
            app_output_events.push(e);
        }
    }
    assert!(app_output_events.iter().any(|e| matches!(
        e,
        Event::OutputGeometry {
            output_id: 3,
            logical_width: 80,
            logical_height: 48,
            transform: OutputTransform::Rotate90,
            scale_num: 3,
            scale_den: 2,
            ..
        }
    )));

    // Remove headless virtual outputs down to 1; removing the last remaining virtual output is rejected.
    runner
        .host_mut()
        .transport_mut()
        .client_send_call(
            shell_conn,
            &encode_req(
                oid(2),
                Request::Shell(ShellRequest::RemoveLogicalOutput {
                    queued_before: 0,
                    output_id: 3,
                }),
            ),
            None,
        )
        .unwrap();
    runner.run_until_idle();
    assert!(runner.pixel_digest(0, OutputId(3)).is_none());

    let _ = runner.host_mut().displays_mut()[0]
        .remove_virtual_output(OutputId(2))
        .unwrap();
    let _ = runner.host_mut().displays_mut()[0]
        .remove_virtual_output(OutputId(1))
        .unwrap();
    assert_eq!(
        runner.host_mut().displays_mut()[0].remove_virtual_output(OutputId(0)),
        Err(DeviceError::InvalidArgument)
    );
    runner.run_until_idle();
    assert_eq!(runner.server_loop().live_output_ids(), vec![0]);
}

#[test]
#[allow(
    clippy::unwrap_used,
    reason = "headless logical/device ID separation test"
)]
fn headless_logical_output_readback_separates_device_and_virtual_id_spaces() {
    use kosmo_proto::{OutputTransform, ReplyStatus, ServerConfig, ShellRequest};
    use kosmo_server::{DEFAULT_TRUSTED_BAR_HEIGHT, PixelFormatSet};
    use kosmo_types::Epoch;

    // Start with 1 device output (device OutputId(0) -> logical 0, 128x96).
    let display_cfg = DisplayDeviceConfig::new(128, 96);
    let host = HeadlessServerHost::with_display_config(display_cfg, DEFAULT_STOP_KEY);
    let mut cfg = ServerLoopConfig::default().with_trusted_bar_height(DEFAULT_TRUSTED_BAR_HEIGHT);
    cfg.base_config = ServerConfig::v0_v2(Epoch::new(1));
    cfg.base_config.output_width = 128;
    cfg.base_config.output_height = 96;
    let pt =
        PolicyTable::new(cfg.base_config.quotas).with_peer(PeerId(1), SessionRole::SHELL, None);
    let policy =
        FullscreenPolicy::new(128, 96).with_trusted_reserved_height(DEFAULT_TRUSTED_BAR_HEIGHT);
    let mut runner = ServerRunner::new(cfg, pt, policy, host).unwrap();
    runner.run_until_idle();

    let shell_conn = runner.host_mut().transport_mut().connect_client(PeerId(1));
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
        runner
            .host_mut()
            .transport_mut()
            .client_send_call(shell_conn, &encode_req(ObjectId::SESSION, req), None)
            .unwrap();
    }
    runner.run_until_idle();
    while runner
        .host_mut()
        .transport_mut()
        .client_recv_reply(shell_conn)
        .is_some()
    {}

    // 1. Shell adds a server-hosted virtual logical output -> assigned logical_output_id = 1
    //    (80x48 Rotate90 @ 3/2 => projected physical 72x120).
    runner
        .host_mut()
        .transport_mut()
        .client_send_call(
            shell_conn,
            &encode_req(
                oid(2),
                Request::Shell(ShellRequest::AddLogicalOutput {
                    queued_before: 0,
                    x: 128,
                    y: 0,
                    width: 80,
                    height: 48,
                    transform: OutputTransform::Rotate90,
                    scale_num: 3,
                    scale_den: 2,
                }),
            ),
            None,
        )
        .unwrap();
    runner.run_until_idle();
    let reply = runner
        .host_mut()
        .transport_mut()
        .client_recv_reply(shell_conn)
        .unwrap();
    let (_, msg) =
        decode_with_interface(&reply, InterfaceId::Session, 2, Direction::Event).unwrap();
    assert_eq!(
        msg,
        Message::Event(Event::Reply {
            status: ReplyStatus::Ok,
            detail: 1,
        })
    );

    // 2. Device dynamically adds device OutputId(1) (96x64) -> assigned server-global logical_output_id = 2!
    let _ = runner.host_mut().displays_mut()[0]
        .add_virtual_output(OutputInfo {
            id: OutputId(1),
            mode: DisplayMode {
                width: 96,
                height: 64,
                refresh_mhz: 60_000,
            },
            formats: PixelFormatSet::from_format(PixelFormat::Rgba8Premul),
            transforms: TransformSet::IDENTITY,
        })
        .unwrap();
    runner.run_until_idle();
    assert_eq!(runner.server_loop().live_output_ids(), vec![0, 1, 2]);

    // 3. ServerRunner resolves strictly by server-global logical_output_id without colliding
    //    virtual logical 1 against device OutputId(1) (logical 2)!
    let d0 = runner.pixel_digest(0, OutputId(0)).expect("logical 0");
    let d1 = runner
        .pixel_digest(0, OutputId(1))
        .expect("logical 1 (virtual)");
    let d2 = runner
        .pixel_digest(0, OutputId(2))
        .expect("logical 2 (device OutputId(1))");
    assert_eq!((d0.desc().width(), d0.desc().height()), (128, 96));
    assert_eq!((d1.desc().width(), d1.desc().height()), (72, 120));
    assert_eq!((d2.desc().width(), d2.desc().height()), (96, 64));

    let s1 = runner
        .strip_pixel_digest(0, OutputId(1), DEFAULT_TRUSTED_BAR_HEIGHT)
        .expect("logical 1 strip");
    let s2 = runner
        .strip_pixel_digest(0, OutputId(2), DEFAULT_TRUSTED_BAR_HEIGHT)
        .expect("logical 2 strip");
    assert_eq!(
        (s1.desc().width(), s1.desc().height()),
        (72, DEFAULT_TRUSTED_BAR_HEIGHT)
    );
    assert_eq!(
        (s2.desc().width(), s2.desc().height()),
        (96, DEFAULT_TRUSTED_BAR_HEIGHT)
    );
}
