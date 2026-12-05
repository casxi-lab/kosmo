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
