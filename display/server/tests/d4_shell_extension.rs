//! Server-side privileged shell extension tests: authorization, singleton slot,
//! initial snapshot, shell surface lifecycle, placement/layer guards, view
//! activation, stop-port integration, overflow preservation, and close cleanup.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "integration test helpers and assertions"
)]

use std::collections::{BTreeMap, VecDeque};

use kosmo_proto::{
    C_E, CallError, DamageRectList, Direction, Event, InterfaceId, MAX_FRAME, Message, ObjectId,
    PROTOCOL_MAJOR, RawDamageRect, ReplyStatus, Request, ServerConfig, SessionRole, ShellEvent,
    ShellLayer, ShellRequest, ShellStopOutcome, ShellStopScope, ShellSurfaceRole, ShellViewRole,
    ViolationReason, decode_event, decode_with_interface, encode_message,
};
use kosmo_scene::{Layer, OutputKey, Rect};
use kosmo_server::{
    Accepted, Call, CommitId, ConnId, CopyFault, CopySource, DeviceEpoch, DeviceError,
    DisplayCapabilities, DisplayDevice, DisplayEvent, DisplayInfo, DisplayMode, HostPartsMut,
    InputDevice, InputDeviceInfo, InputEvent, InputKind, LayoutHint, NoopPolicy, OutputId,
    OutputInfo, PanelPower, PeerId, PixelFormatSet, PolicyDecision, PolicyEvent, PolicyLayer,
    PolicyOutputId, PolicyRect, PolicyRole, PolicySessionId, PolicyTable, PolicyViewId, Scanout,
    ScanoutId, ScanoutRect, ServerCore, ServerHost, ServerLoop, ServerLoopConfig, ServerSessionId,
    ServerWaitEnd, SessionTransport, StopError, StopId, StopPort, StopProgress, StopRejected,
    StopReport, StopRequest, StopScope, TransformSet, TransportError, WindowPolicy,
};
use kosmo_types::{Epoch, HidUsage, InputRecord, MonoTime, PixelFormat};

fn oid(raw: u32) -> ObjectId {
    ObjectId::new(raw).unwrap()
}

fn encode_req(object: ObjectId, req: Request) -> Vec<u8> {
    let mut buf = [0_u8; MAX_FRAME];
    let len = encode_message(object, &Message::Request(req), &mut buf).unwrap();
    buf[..len].to_vec()
}

fn decode_session_evt(bytes: &[u8]) -> Event {
    let (_, msg) = decode_with_interface(bytes, InterfaceId::Session, 1, Direction::Event).unwrap();
    match msg {
        Message::Event(evt) => evt,
        other => panic!("expected Event, got {other:?}"),
    }
}

fn establish<P: WindowPolicy>(core: &mut ServerCore<P>, sess: ServerSessionId) -> Event {
    let hello = encode_req(
        ObjectId::SESSION,
        Request::Hello {
            queued_before: 0,
            major: PROTOCOL_MAJOR,
            session_version: 1,
        },
    );
    let step = core.send_request(sess, &hello, 0, 0);
    assert!(!step.closed);
    decode_session_evt(&step.reply.expect("Welcome reply"))
}

fn send_call_ok<P: WindowPolicy>(
    core: &mut ServerCore<P>,
    sess: ServerSessionId,
    target: ObjectId,
    req: Request,
    att_objs: usize,
    att_bytes: usize,
) {
    let frame = encode_req(target, req);
    let step = core.send_request(sess, &frame, att_objs, att_bytes);
    assert!(!step.closed);
    let evt = decode_session_evt(&step.reply.expect("Reply"));
    assert_eq!(
        evt,
        Event::Reply {
            status: ReplyStatus::Ok,
            detail: 0,
        }
    );
}

#[allow(
    clippy::too_many_arguments,
    reason = "test helper asserting Class A error reply"
)]
fn send_call_err<P: WindowPolicy>(
    core: &mut ServerCore<P>,
    sess: ServerSessionId,
    target: ObjectId,
    req: Request,
    att_objs: usize,
    att_bytes: usize,
    expected_err: CallError,
    expected_detail: u32,
) {
    let frame = encode_req(target, req);
    let step = core.send_request(sess, &frame, att_objs, att_bytes);
    assert!(!step.closed);
    let evt = decode_session_evt(&step.reply.expect("Reply"));
    assert_eq!(
        evt,
        Event::Reply {
            status: ReplyStatus::Error(expected_err),
            detail: expected_detail,
        }
    );
}

fn send_queued<P: WindowPolicy>(
    core: &mut ServerCore<P>,
    sess: ServerSessionId,
    target: ObjectId,
    req: Request,
) {
    let frame = encode_req(target, req);
    let step = core.send_request(sess, &frame, 0, 0);
    assert!(!step.closed);
    assert!(step.reply.is_none());
}

fn drain_decoded_events<P: WindowPolicy>(
    core: &mut ServerCore<P>,
    sess: ServerSessionId,
) -> Vec<(ObjectId, Event)> {
    let mut out = Vec::new();
    while let Some(frame) = core.pop_event(sess) {
        let table = *core.session(sess).unwrap().object_table();
        let decoded = decode_event(&frame, &table).expect("decode session event");
        out.push((decoded.object, decoded.event));
    }
    out
}

/// Test window policy that places application views fullscreen, places shell
/// views in the shell layer without stealing focus, handles activation, and
/// falls back to the previous application view on disappearance.
struct TestShellPolicy {
    width: u32,
    height: u32,
    app_views: Vec<(PolicyViewId, PolicySessionId)>,
    focused: Option<PolicyViewId>,
    foreground: Option<PolicySessionId>,
    activated_log: Vec<PolicyViewId>,
}

impl TestShellPolicy {
    fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            app_views: Vec::new(),
            focused: None,
            foreground: None,
            activated_log: Vec::new(),
        }
    }
}

impl WindowPolicy for TestShellPolicy {
    fn handle(&mut self, event: PolicyEvent, out: &mut Vec<PolicyDecision>) {
        match event {
            PolicyEvent::ViewCreated {
                session,
                view,
                role,
            } => {
                if role == PolicyRole::Shell {
                    out.push(PolicyDecision::Place {
                        view,
                        output: PolicyOutputId(0),
                        layer: PolicyLayer::Shell,
                        rect: PolicyRect::new(0, 0, self.width, self.height),
                    });
                    return;
                }
                self.app_views.push((view, session));
                self.focused = Some(view);
                self.foreground = Some(session);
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
            PolicyEvent::ShellActivateView { view } => {
                self.activated_log.push(view);
                if let Some((v, s)) = self.app_views.iter().find(|&&(vv, _)| vv == view).copied() {
                    self.app_views.retain(|&(vv, _)| vv != v);
                    self.app_views.push((v, s));
                    self.focused = Some(v);
                    self.foreground = Some(s);
                    out.push(PolicyDecision::Raise { view: v });
                    out.push(PolicyDecision::SetFocus { view: Some(v) });
                    out.push(PolicyDecision::SetForeground { session: Some(s) });
                }
            }
            PolicyEvent::ViewDestroyed { view, .. } => {
                self.app_views.retain(|&(v, _)| v != view);
                if self.focused == Some(view) {
                    let fb = self.app_views.last().copied();
                    self.focused = fb.map(|(v, _)| v);
                    self.foreground = fb.map(|(_, s)| s);
                    out.push(PolicyDecision::SetFocus { view: self.focused });
                    out.push(PolicyDecision::SetForeground {
                        session: self.foreground,
                    });
                }
            }
            PolicyEvent::SessionClosed { session } => {
                let lost = self
                    .focused
                    .is_some_and(|fv| self.app_views.iter().any(|&(v, s)| v == fv && s == session));
                self.app_views.retain(|&(_, s)| s != session);
                if lost || self.foreground == Some(session) {
                    let fb = self.app_views.last().copied();
                    self.focused = fb.map(|(v, _)| v);
                    self.foreground = fb.map(|(_, s)| s);
                    out.push(PolicyDecision::SetFocus { view: self.focused });
                    out.push(PolicyDecision::SetForeground {
                        session: self.foreground,
                    });
                }
            }
            _ => {}
        }
    }
}

#[test]
fn non_shell_sessions_receive_permission_denied_and_stay_usable() {
    let cfg = ServerConfig::v0_default(Epoch::new(1));
    let app_peer = PeerId(10);
    let pt = PolicyTable::new(cfg.quotas).with_peer(app_peer, SessionRole::APPLICATION, None);
    let mut core = ServerCore::new(cfg, 4, &[], pt, NoopPolicy).unwrap();

    // Application session
    let app = core.open_session(app_peer).unwrap();
    let _ = establish(&mut core, app);
    send_call_err(
        &mut core,
        app,
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: 0x0100,
            version: 1,
            new_id: oid(2),
        },
        0,
        0,
        CallError::PermissionDenied,
        0x0100,
    );
    assert!(!core.session_is_closed(app));
    // Session remains usable and object ID 2 was not consumed.
    send_call_ok(
        &mut core,
        app,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(2),
            version: 1,
        },
        0,
        0,
    );

    // Restricted (unknown) peer session
    let restricted = core.open_session(PeerId(999)).unwrap();
    let _ = establish(&mut core, restricted);
    send_call_err(
        &mut core,
        restricted,
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: 0x0100,
            version: 1,
            new_id: oid(2),
        },
        0,
        0,
        CallError::PermissionDenied,
        0x0100,
    );
    assert!(!core.session_is_closed(restricted));
    send_call_ok(
        &mut core,
        restricted,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(2),
            version: 1,
        },
        0,
        0,
    );
}

#[test]
fn singleton_shell_slot_snapshot_surface_commit_placement_activate_and_cleanup() {
    let mut cfg = ServerConfig::v0_default(Epoch::new(1));
    cfg.output_width = 800;
    cfg.output_height = 480;
    let app1_peer = PeerId(1);
    let app2_peer = PeerId(2);
    let shell1_peer = PeerId(3);
    let shell2_peer = PeerId(4);
    let pt = PolicyTable::new(cfg.quotas)
        .with_peer(app1_peer, SessionRole::APPLICATION, None)
        .with_peer(app2_peer, SessionRole::APPLICATION, None)
        .with_peer(shell1_peer, SessionRole::SHELL, None)
        .with_peer(shell2_peer, SessionRole::SHELL, None);
    let mut core = ServerCore::new(cfg, 8, &[], pt, TestShellPolicy::new(800, 480)).unwrap();

    // Open two app views BEFORE the shell binds so Bind(ShellManager) delivers an initial snapshot.
    let app1 = core.open_session(app1_peer).unwrap();
    let _ = establish(&mut core, app1);
    send_call_ok(
        &mut core,
        app1,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(2),
            version: 1,
        },
        0,
        0,
    );
    send_call_ok(
        &mut core,
        app1,
        ObjectId::SESSION,
        Request::CreateAppView {
            queued_before: 0,
            new_id: oid(3),
            version: 1,
            surface: oid(2),
        },
        0,
        0,
    );

    let app2 = core.open_session(app2_peer).unwrap();
    let _ = establish(&mut core, app2);
    send_call_ok(
        &mut core,
        app2,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(2),
            version: 1,
        },
        0,
        0,
    );
    send_call_ok(
        &mut core,
        app2,
        ObjectId::SESSION,
        Request::CreateAppView {
            queued_before: 0,
            new_id: oid(3),
            version: 1,
            surface: oid(2),
        },
        0,
        0,
    );

    // Open shell1 (gets singleton shell slot) and shell2 (withheld).
    let shell1 = core.open_session(shell1_peer).unwrap();
    let _ = establish(&mut core, shell1);
    let shell2 = core.open_session(shell2_peer).unwrap();
    let welcome2 = establish(&mut core, shell2);
    if let Event::Welcome { interfaces, .. } = welcome2 {
        assert_eq!(interfaces.len(), 6);
        assert_eq!(interfaces.version_of(InterfaceId::ShellManager), None);
    } else {
        panic!("expected Welcome");
    }
    send_call_err(
        &mut core,
        shell2,
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: 0x0100,
            version: 1,
            new_id: oid(2),
        },
        0,
        0,
        CallError::PermissionDenied,
        0x0100,
    );

    // shell1 binds ShellManager and receives snapshot (views 1, 2 in ascending order) + ActiveViewChanged(2).
    send_call_ok(
        &mut core,
        shell1,
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: 0x0100,
            version: 1,
            new_id: oid(2),
        },
        0,
        0,
    );
    let snap_evts = drain_decoded_events(&mut core, shell1);
    assert_eq!(
        snap_evts,
        vec![
            (
                oid(2),
                Event::Shell(ShellEvent::ViewAppeared {
                    view_id: 1,
                    session_id: app1.0,
                    role: ShellViewRole::Application,
                })
            ),
            (
                oid(2),
                Event::Shell(ShellEvent::ViewAppeared {
                    view_id: 2,
                    session_id: app2.0,
                    role: ShellViewRole::Application,
                })
            ),
            (
                oid(2),
                Event::Shell(ShellEvent::ActiveViewChanged {
                    view_id: 2,
                    session_id: app2.0,
                    focus_gen: core.focus_generation().get(),
                })
            ),
        ]
    );

    // Create shell surface + buffer, verify reserved Configure + ViewAppeared(Shell), commit + BufferReleased.
    send_call_ok(
        &mut core,
        shell1,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(3),
            version: 1,
        },
        0,
        0,
    );
    send_call_ok(
        &mut core,
        shell1,
        ObjectId::SESSION,
        Request::CreateBuffer {
            queued_before: 0,
            new_id: oid(4),
            version: 1,
            width: 800,
            height: 24,
            stride: 3200,
            format: PixelFormat::Rgba8Premul,
        },
        1,
        800 * 24 * 4,
    );
    send_call_ok(
        &mut core,
        shell1,
        oid(2),
        Request::Shell(ShellRequest::CreateShellSurface {
            queued_before: 0,
            new_id: oid(5),
            version: 1,
            surface: oid(3),
            role: ShellSurfaceRole::StatusBar,
        }),
        0,
        0,
    );
    let create_evts = drain_decoded_events(&mut core, shell1);
    assert_eq!(
        create_evts,
        vec![
            (
                oid(5),
                Event::Shell(ShellEvent::Configure {
                    width: 800,
                    height: 480,
                })
            ),
            (
                oid(2),
                Event::Shell(ShellEvent::ViewAppeared {
                    view_id: 3,
                    session_id: shell1.0,
                    role: ShellViewRole::Shell,
                })
            ),
        ]
    );

    // SetPlacement negative checks: non-Shell layers (including Trusted), zero dims, out-of-bounds.
    for bad_layer in [
        ShellLayer::Background,
        ShellLayer::Application,
        ShellLayer::Overlay,
        ShellLayer::Trusted,
    ] {
        send_call_err(
            &mut core,
            shell1,
            oid(5),
            Request::Shell(ShellRequest::SetPlacement {
                queued_before: 0,
                layer: bad_layer,
                x: 0,
                y: 0,
                width: 800,
                height: 24,
            }),
            0,
            0,
            CallError::PermissionDenied,
            0x0101,
        );
    }
    send_call_err(
        &mut core,
        shell1,
        oid(5),
        Request::Shell(ShellRequest::SetPlacement {
            queued_before: 0,
            layer: ShellLayer::Shell,
            x: 0,
            y: 0,
            width: 0,
            height: 24,
        }),
        0,
        0,
        CallError::InvalidArgument,
        0,
    );
    send_call_err(
        &mut core,
        shell1,
        oid(5),
        Request::Shell(ShellRequest::SetPlacement {
            queued_before: 0,
            layer: ShellLayer::Shell,
            x: 700,
            y: 0,
            width: 200,
            height: 24,
        }),
        0,
        0,
        CallError::InvalidArgument,
        0,
    );
    assert!(!core.session_is_closed(shell1));

    // Valid Shell placement updates ViewTree and emits reserved Configure(800, 24).
    send_call_ok(
        &mut core,
        shell1,
        oid(5),
        Request::Shell(ShellRequest::SetPlacement {
            queued_before: 0,
            layer: ShellLayer::Shell,
            x: 0,
            y: 0,
            width: 800,
            height: 24,
        }),
        0,
        0,
    );
    assert_eq!(
        core.view_output_rect(3),
        Some((OutputKey::new(0), Rect::new(0, 0, 800, 24)))
    );
    assert_eq!(
        drain_decoded_events(&mut core, shell1),
        vec![(
            oid(5),
            Event::Shell(ShellEvent::Configure {
                width: 800,
                height: 24,
            })
        )]
    );

    // Commit buffer to shell surface and latch -> BufferReleased.
    let mut dmg = DamageRectList::new();
    dmg.push(RawDamageRect::new(0, 0, 800, 24)).unwrap();
    send_queued(
        &mut core,
        shell1,
        oid(3),
        Request::SurfaceCommit {
            seq: 1,
            buffer: oid(4),
            damage: dmg,
        },
    );
    assert!(core.latch_and_complete(shell1, oid(3)));
    assert_eq!(
        drain_decoded_events(&mut core, shell1),
        vec![(oid(4), Event::BufferReleased { commit_seq: 1 })]
    );

    // ActivateView rejects shell view (3) and unknown view (99) without closing.
    send_call_err(
        &mut core,
        shell1,
        oid(2),
        Request::Shell(ShellRequest::ActivateView {
            queued_before: 1,
            view_id: 3,
        }),
        0,
        0,
        CallError::InvalidArgument,
        0,
    );
    send_call_err(
        &mut core,
        shell1,
        oid(2),
        Request::Shell(ShellRequest::ActivateView {
            queued_before: 1,
            view_id: 99,
        }),
        0,
        0,
        CallError::InvalidArgument,
        0,
    );

    // ActivateView(1) routes through policy and emits ActiveViewChanged(1, app1).
    send_call_ok(
        &mut core,
        shell1,
        oid(2),
        Request::Shell(ShellRequest::ActivateView {
            queued_before: 1,
            view_id: 1,
        }),
        0,
        0,
    );
    assert_eq!(core.policy().activated_log, vec![PolicyViewId(1)]);
    assert_eq!(
        drain_decoded_events(&mut core, shell1),
        vec![(
            oid(2),
            Event::Shell(ShellEvent::ActiveViewChanged {
                view_id: 1,
                session_id: app1.0,
                focus_gen: core.focus_generation().get(),
            })
        )]
    );

    // RequestStop negative cases: self-stop -> PermissionDenied, unknown -> InvalidArgument.
    send_call_err(
        &mut core,
        shell1,
        oid(2),
        Request::Shell(ShellRequest::RequestStop {
            queued_before: 1,
            session_id: shell1.0,
            scope: ShellStopScope::FocusedJobs,
        }),
        0,
        0,
        CallError::PermissionDenied,
        0x0100,
    );
    send_call_err(
        &mut core,
        shell1,
        oid(2),
        Request::Shell(ShellRequest::RequestStop {
            queued_before: 1,
            session_id: 9999,
            scope: ShellStopScope::FocusedJobs,
        }),
        0,
        0,
        CallError::InvalidArgument,
        0,
    );

    // Closing app1 emits ViewDisappeared(1) + ActiveViewChanged(0,0) + fallback ActiveViewChanged(2, app2).
    core.close_session(app1);
    let close_evts = drain_decoded_events(&mut core, shell1);
    assert!(close_evts.iter().any(|&(obj, ev)| {
        obj == oid(2)
            && ev
                == Event::Shell(ShellEvent::ViewDisappeared {
                    view_id: 1,
                    session_id: app1.0,
                })
    }));
    assert!(matches!(
        close_evts.last(),
        Some(&(
            obj,
            Event::Shell(ShellEvent::ActiveViewChanged {
                view_id: 2,
                session_id,
                ..
            })
        )) if obj == oid(2) && session_id == app2.0
    ));

    // Close app2 -> no foreground; RequestStop(0) returns InvalidArgument.
    core.close_session(app2);
    let _ = drain_decoded_events(&mut core, shell1);
    send_call_err(
        &mut core,
        shell1,
        oid(2),
        Request::Shell(ShellRequest::RequestStop {
            queued_before: 1,
            session_id: 0,
            scope: ShellStopScope::FocusedJobs,
        }),
        0,
        0,
        CallError::InvalidArgument,
        0,
    );

    // DestroyManager preserves existing ShellSurface (oid(5)).
    send_queued(
        &mut core,
        shell1,
        oid(2),
        Request::Shell(ShellRequest::DestroyManager),
    );
    assert_eq!(
        core.session(shell1).unwrap().object_table().get(oid(2)),
        None
    );
    assert_eq!(
        core.session(shell1).unwrap().object_table().get(oid(5)),
        Some((InterfaceId::ShellSurface, 1))
    );
    send_call_ok(
        &mut core,
        shell1,
        oid(5),
        Request::Shell(ShellRequest::SetPlacement {
            queued_before: 2,
            layer: ShellLayer::Shell,
            x: 0,
            y: 456,
            width: 800,
            height: 24,
        }),
        0,
        0,
    );

    // Closing shell1 zeros live child objects and frees the singleton slot.
    core.close_session(shell1);
    assert_eq!(core.session(shell1).unwrap().live_child_objects(), 0);
    assert_eq!(core.policy_table().active_shell_session(), None);
}

#[test]
fn ordinary_queue_overflow_preserves_all_five_reserved_shell_events() {
    let mut cfg = ServerConfig::v0_default(Epoch::new(1));
    cfg.output_width = 800;
    cfg.output_height = 480;
    let app_peer = PeerId(10);
    let shell_peer = PeerId(20);
    let pt = PolicyTable::new(cfg.quotas)
        .with_peer(app_peer, SessionRole::APPLICATION, None)
        .with_peer(shell_peer, SessionRole::SHELL, None);
    let mut core = ServerCore::new(cfg, 4, &[], pt, TestShellPolicy::new(800, 480)).unwrap();

    let shell = core.open_session(shell_peer).unwrap();
    let _ = establish(&mut core, shell);
    send_call_ok(
        &mut core,
        shell,
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: 0x0100,
            version: 1,
            new_id: oid(2),
        },
        0,
        0,
    );
    send_call_ok(
        &mut core,
        shell,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(3),
            version: 1,
        },
        0,
        0,
    );
    send_call_ok(
        &mut core,
        shell,
        oid(2),
        Request::Shell(ShellRequest::CreateShellSurface {
            queued_before: 0,
            new_id: oid(4),
            version: 1,
            surface: oid(3),
            role: ShellSurfaceRole::StatusBar,
        }),
        0,
        0,
    );
    let _ = drain_decoded_events(&mut core, shell);

    // Fill all C_E = 64 ordinary slots and trigger overflow with a 65th Ping.
    for _ in 0..C_E {
        assert!(core.send_ping(shell));
    }
    assert!(!core.send_ping(shell));

    // Now emit all 5 reserved shell events while the session is in ordinary overflow:
    // 1. Configure (via SetPlacement)
    send_call_ok(
        &mut core,
        shell,
        oid(4),
        Request::Shell(ShellRequest::SetPlacement {
            queued_before: 0,
            layer: ShellLayer::Shell,
            x: 0,
            y: 0,
            width: 800,
            height: 24,
        }),
        0,
        0,
    );
    // 2. ViewAppeared + 3. ActiveViewChanged (from new app view)
    let app = core.open_session(app_peer).unwrap();
    let _ = establish(&mut core, app);
    send_call_ok(
        &mut core,
        app,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(2),
            version: 1,
        },
        0,
        0,
    );
    send_call_ok(
        &mut core,
        app,
        ObjectId::SESSION,
        Request::CreateAppView {
            queued_before: 0,
            new_id: oid(3),
            version: 1,
            surface: oid(2),
        },
        0,
        0,
    );
    // 4. StopReported
    core.deliver_shell_stop_outcome(42, ShellStopOutcome::Accepted);
    // 5. ViewDisappeared (by closing app)
    core.close_session(app);

    // Drain events: expect 64 Pings + Overflow + all 5 shell event kinds preserved.
    let mut saw_configure = false;
    let mut saw_appeared = false;
    let mut saw_active = false;
    let mut saw_stop = false;
    let mut saw_disappeared = false;
    while let Some(frame) = core.pop_event(shell) {
        let table = *core.session(shell).unwrap().object_table();
        if let Ok(decoded) = decode_event(&frame, &table) {
            match decoded.event {
                Event::Shell(ShellEvent::Configure {
                    width: 800,
                    height: 24,
                }) => saw_configure = true,
                Event::Shell(ShellEvent::ViewAppeared { .. }) => saw_appeared = true,
                Event::Shell(ShellEvent::ActiveViewChanged { .. }) => saw_active = true,
                Event::Shell(ShellEvent::StopReported {
                    stop_id: 42,
                    outcome: ShellStopOutcome::Accepted,
                }) => saw_stop = true,
                Event::Shell(ShellEvent::ViewDisappeared { .. }) => saw_disappeared = true,
                _ => {}
            }
        }
    }
    assert!(saw_configure, "Configure must survive ordinary overflow");
    assert!(saw_appeared, "ViewAppeared must survive ordinary overflow");
    assert!(
        saw_active,
        "ActiveViewChanged must survive ordinary overflow"
    );
    assert!(saw_stop, "StopReported must survive ordinary overflow");
    assert!(
        saw_disappeared,
        "ViewDisappeared must survive ordinary overflow"
    );
}

// --- Minimal mock ServerHost for ServerLoop + StopPort integration tests ---

struct MockDisplay {
    info: DisplayInfo,
    next_scanout: u64,
    next_commit: u64,
}

impl MockDisplay {
    fn new(width: u32, height: u32) -> Self {
        Self {
            info: DisplayInfo {
                epoch: DeviceEpoch::new(1).unwrap(),
                capabilities: DisplayCapabilities {
                    vblank: false,
                    released: false,
                    max_scanouts: 2,
                    panel_power: false,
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
            },
            next_scanout: 1,
            next_commit: 1,
        }
    }
}

impl DisplayDevice for MockDisplay {
    fn info(&self) -> DisplayInfo {
        self.info.clone()
    }

    fn alloc_scanout(
        &mut self,
        output: OutputId,
        format: PixelFormat,
    ) -> Result<Scanout, DeviceError> {
        let id = ScanoutId(self.next_scanout);
        self.next_scanout += 1;
        let mode = self.info.outputs[0].mode;
        Ok(Scanout {
            id,
            epoch: self.info.epoch,
            output,
            width: mode.width,
            height: mode.height,
            stride: mode.width * format.bytes_per_pixel(),
            format,
        })
    }

    fn write_scanout(
        &mut self,
        _scanout: ScanoutId,
        _rect: ScanoutRect,
        _pixels: &[u8],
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
        let id = CommitId(self.next_commit);
        self.next_commit += 1;
        Ok(id)
    }

    fn take_events(&mut self, _out: &mut Vec<DisplayEvent>) -> usize {
        0
    }

    fn set_power(&mut self, _output: OutputId, _power: PanelPower) -> Result<(), DeviceError> {
        Ok(())
    }
}

struct MockInput;

impl InputDevice for MockInput {
    fn info(&self) -> InputDeviceInfo {
        InputDeviceInfo {
            epoch: DeviceEpoch::new(1).unwrap(),
            kind: InputKind::Keyboard,
            layout: LayoutHint(0),
            reserved_keys: Vec::new(),
        }
    }

    fn take_records(&mut self, _out: &mut Vec<InputRecord>) -> usize {
        0
    }

    fn query_state(&self, _out: &mut Vec<HidUsage>) -> Result<(), DeviceError> {
        Ok(())
    }

    fn take_events(&mut self, _out: &mut Vec<InputEvent>) -> usize {
        0
    }
}

struct MockTransport {
    accepts: VecDeque<Accepted>,
    calls: BTreeMap<ConnId, VecDeque<Vec<u8>>>,
    replies: BTreeMap<ConnId, VecDeque<Vec<u8>>>,
    events: BTreeMap<ConnId, VecDeque<Vec<u8>>>,
    events_taken: BTreeMap<ConnId, u64>,
}

impl MockTransport {
    fn new() -> Self {
        Self {
            accepts: VecDeque::new(),
            calls: BTreeMap::new(),
            replies: BTreeMap::new(),
            events: BTreeMap::new(),
            events_taken: BTreeMap::new(),
        }
    }

    fn connect(&mut self, conn: ConnId, peer: PeerId) {
        self.accepts.push_back(Accepted { conn, peer });
    }

    fn push_call(&mut self, conn: ConnId, frame: Vec<u8>) {
        self.calls.entry(conn).or_default().push_back(frame);
    }

    fn pop_reply(&mut self, conn: ConnId) -> Option<Vec<u8>> {
        self.replies.get_mut(&conn)?.pop_front()
    }

    fn drain_events(&mut self, conn: ConnId) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        if let Some(q) = self.events.get_mut(&conn) {
            while let Some(ev) = q.pop_front() {
                *self.events_taken.entry(conn).or_insert(0) += 1;
                out.push(ev);
            }
        }
        out
    }
}

impl SessionTransport for MockTransport {
    type Memory = Vec<u8>;

    fn accept(&mut self) -> Option<Accepted> {
        self.accepts.pop_front()
    }

    fn take_call(&mut self, conn: ConnId, out: &mut [u8]) -> Option<Call<Self::Memory>> {
        let frame = self.calls.get_mut(&conn)?.pop_front()?;
        out[..frame.len()].copy_from_slice(&frame);
        Some(Call {
            len: frame.len(),
            memory: None,
        })
    }

    fn take_queued(&mut self, _conn: ConnId, _out: &mut [u8]) -> Option<usize> {
        None
    }

    fn reply(&mut self, conn: ConnId, frame: &[u8]) -> Result<(), TransportError> {
        self.replies
            .entry(conn)
            .or_default()
            .push_back(frame.to_vec());
        Ok(())
    }

    fn post(&mut self, conn: ConnId, frame: &[u8]) -> Result<(), TransportError> {
        self.events
            .entry(conn)
            .or_default()
            .push_back(frame.to_vec());
        Ok(())
    }

    fn events_taken(&self, conn: ConnId) -> u64 {
        self.events_taken.get(&conn).copied().unwrap_or(0)
    }

    fn close(&mut self, _conn: ConnId) {}

    fn ended(&mut self) -> Option<ConnId> {
        None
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

    fn drop_memory(&mut self, _mem: Self::Memory) {}
}

struct MockStopPort {
    responses: VecDeque<Result<StopProgress, StopError>>,
    next_id: u64,
    reports: VecDeque<StopReport>,
    submitted: Vec<StopRequest>,
}

impl MockStopPort {
    fn new(responses: Vec<Result<StopProgress, StopError>>) -> Self {
        Self {
            responses: responses.into(),
            next_id: 1,
            reports: VecDeque::new(),
            submitted: Vec::new(),
        }
    }
}

impl StopPort for MockStopPort {
    fn request(&mut self, req: StopRequest) -> Result<StopId, StopError> {
        self.submitted.push(req);
        match self
            .responses
            .pop_front()
            .unwrap_or(Ok(StopProgress::Accepted))
        {
            Ok(progress) => {
                let id = StopId(self.next_id);
                self.next_id += 1;
                self.reports.push_back(StopReport { id, progress });
                Ok(id)
            }
            Err(err) => Err(err),
        }
    }

    fn take_reports(&mut self, out: &mut Vec<StopReport>) -> usize {
        let mut n = 0;
        while let Some(rep) = self.reports.pop_front() {
            out.push(rep);
            n += 1;
        }
        n
    }
}

struct MockHost {
    displays: Vec<MockDisplay>,
    inputs: Vec<MockInput>,
    transport: MockTransport,
    stop_port: MockStopPort,
}

impl ServerHost for MockHost {
    type Display = MockDisplay;
    type Input = MockInput;
    type Transport = MockTransport;
    type Stop = MockStopPort;

    fn now(&self) -> MonoTime {
        MonoTime::from_nanos(1_000)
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

#[test]
fn server_loop_forwards_request_stop_and_reports_all_outcomes() {
    let app_peer = PeerId(10);
    let shell_peer = PeerId(20);
    let cfg = ServerLoopConfig::default();
    let pt = PolicyTable::new(cfg.base_config.quotas)
        .with_peer(app_peer, SessionRole::APPLICATION, None)
        .with_peer(shell_peer, SessionRole::SHELL, None);

    let mut host = MockHost {
        displays: vec![MockDisplay::new(800, 480)],
        inputs: vec![MockInput],
        transport: MockTransport::new(),
        stop_port: MockStopPort::new(vec![
            Ok(StopProgress::Accepted),
            Ok(StopProgress::Rejected(StopRejected::UnknownPeer)),
            Ok(StopProgress::Rejected(StopRejected::Denied)),
            Ok(StopProgress::Rejected(StopRejected::Failed)),
            Err(StopError::Full),
            Err(StopError::Failed),
            Ok(StopProgress::Accepted),
        ]),
    };

    let mut loop_rt = ServerLoop::new(cfg, pt, TestShellPolicy::new(800, 480), &mut host).unwrap();

    let app_conn = ConnId(1);
    let shell_conn = ConnId(2);
    host.transport.connect(app_conn, app_peer);
    host.transport.connect(shell_conn, shell_peer);
    host.transport.push_call(
        app_conn,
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
        app_conn,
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
        app_conn,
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
    host.transport.push_call(
        shell_conn,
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
        shell_conn,
        encode_req(
            ObjectId::SESSION,
            Request::Bind {
                queued_before: 0,
                interface: 0x0100,
                version: 1,
                new_id: oid(2),
            },
        ),
    );
    loop_rt.run_until_idle(&mut host, 16);
    assert!(host.transport.pop_reply(app_conn).is_some());
    assert!(host.transport.pop_reply(app_conn).is_some());
    assert!(host.transport.pop_reply(app_conn).is_some());
    assert!(host.transport.pop_reply(shell_conn).is_some());
    assert!(host.transport.pop_reply(shell_conn).is_some());
    let _ = host.transport.drain_events(shell_conn);

    // Find app session ID.
    let app_sess_id = loop_rt.core().session_by_peer(app_peer).unwrap().id().0;

    // Submit 7 RequestStop calls covering explicit target outcomes plus session_id == 0 foreground stop.
    let expected = [
        (app_sess_id, 1_u64, ShellStopOutcome::Accepted),
        (app_sess_id, 2, ShellStopOutcome::RejectedUnknownPeer),
        (app_sess_id, 3, ShellStopOutcome::RejectedDenied),
        (app_sess_id, 4, ShellStopOutcome::RejectedFailed),
        (app_sess_id, 0, ShellStopOutcome::QueueFull),
        (app_sess_id, 0, ShellStopOutcome::RejectedFailed),
        (0, 5, ShellStopOutcome::Accepted),
    ];

    for (target_session, expected_id, expected_outcome) in expected {
        host.transport.push_call(
            shell_conn,
            encode_req(
                oid(2),
                Request::Shell(ShellRequest::RequestStop {
                    queued_before: 0,
                    session_id: target_session,
                    scope: ShellStopScope::FocusedJobs,
                }),
            ),
        );
        loop_rt.run_until_idle(&mut host, 8);
        let reply = host.transport.pop_reply(shell_conn).expect("stop reply");
        assert_eq!(
            decode_session_evt(&reply),
            Event::Reply {
                status: ReplyStatus::Ok,
                detail: 0,
            }
        );
        let raw_evts = host.transport.drain_events(shell_conn);
        let decoded: Vec<Event> = raw_evts
            .iter()
            .map(|b| {
                let (_, msg) =
                    decode_with_interface(b, InterfaceId::ShellManager, 1, Direction::Event)
                        .unwrap();
                match msg {
                    Message::Event(e) => e,
                    other => panic!("unexpected: {other:?}"),
                }
            })
            .collect();
        assert_eq!(
            decoded,
            vec![Event::Shell(ShellEvent::StopReported {
                stop_id: expected_id,
                outcome: expected_outcome,
            })]
        );
    }
    assert_eq!(loop_rt.stop_port_full_count(), 1);
    assert_eq!(host.stop_port.submitted.len(), 7);
    for req in &host.stop_port.submitted {
        assert_eq!(req.peer, app_peer);
        assert_eq!(req.scope, StopScope::FocusedJobs);
    }
    assert_eq!(
        loop_rt.stop_reports(),
        &[
            StopReport {
                id: StopId(1),
                progress: StopProgress::Accepted,
            },
            StopReport {
                id: StopId(2),
                progress: StopProgress::Rejected(StopRejected::UnknownPeer),
            },
            StopReport {
                id: StopId(3),
                progress: StopProgress::Rejected(StopRejected::Denied),
            },
            StopReport {
                id: StopId(4),
                progress: StopProgress::Rejected(StopRejected::Failed),
            },
            StopReport {
                id: StopId(5),
                progress: StopProgress::Accepted,
            },
        ]
    );
}

#[test]
fn dual_role_session_places_app_and_shell_views_distinctly_without_focus_theft() {
    let mut cfg = ServerConfig::v0_default(Epoch::new(1));
    cfg.output_width = 800;
    cfg.output_height = 480;
    let dual_peer = PeerId(42);
    let dual_role = SessionRole {
        application: true,
        shell: true,
    };
    let pt = PolicyTable::new(cfg.quotas).with_peer(dual_peer, dual_role, None);
    let mut core = ServerCore::new(cfg, 4, &[], pt, TestShellPolicy::new(800, 480)).unwrap();

    let sess = core.open_session(dual_peer).unwrap();
    let _ = establish(&mut core, sess);
    send_call_ok(
        &mut core,
        sess,
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: 0x0100,
            version: 1,
            new_id: oid(2),
        },
        0,
        0,
    );
    let _ = drain_decoded_events(&mut core, sess);

    // Create an AppView in the dual-role session.
    send_call_ok(
        &mut core,
        sess,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(3),
            version: 1,
        },
        0,
        0,
    );
    send_call_ok(
        &mut core,
        sess,
        ObjectId::SESSION,
        Request::CreateAppView {
            queued_before: 0,
            new_id: oid(4),
            version: 1,
            surface: oid(3),
        },
        0,
        0,
    );
    let app_evts = drain_decoded_events(&mut core, sess);
    let app_view_id = app_evts
        .iter()
        .find_map(|(_, e)| match *e {
            Event::Shell(ShellEvent::ViewAppeared {
                view_id,
                role: ShellViewRole::Application,
                ..
            }) => Some(view_id),
            _ => None,
        })
        .expect("app view appeared");

    // Create a ShellSurface in the SAME dual-role session.
    send_call_ok(
        &mut core,
        sess,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(5),
            version: 1,
        },
        0,
        0,
    );
    send_call_ok(
        &mut core,
        sess,
        oid(2),
        Request::Shell(ShellRequest::CreateShellSurface {
            queued_before: 0,
            new_id: oid(6),
            version: 1,
            surface: oid(5),
            role: ShellSurfaceRole::StatusBar,
        }),
        0,
        0,
    );
    let shell_evts = drain_decoded_events(&mut core, sess);
    let shell_view_id = shell_evts
        .iter()
        .find_map(|(_, e)| match *e {
            Event::Shell(ShellEvent::ViewAppeared {
                view_id,
                role: ShellViewRole::Shell,
                ..
            }) => Some(view_id),
            _ => None,
        })
        .expect("shell view appeared");

    assert_eq!(core.policy_rejections(), 0);
    let app_scene = core
        .scene()
        .view(kosmo_scene::ViewKey::new(app_view_id))
        .expect("app scene view");
    assert_eq!(
        app_scene.placement.expect("app placement").layer,
        Layer::Application
    );
    let shell_scene = core
        .scene()
        .view(kosmo_scene::ViewKey::new(shell_view_id))
        .expect("shell scene view");
    assert_eq!(
        shell_scene.placement.expect("shell placement").layer,
        Layer::Shell
    );
    assert_eq!(
        core.focus_holder(),
        Some(kosmo_focus::ViewKey::new(app_view_id))
    );
    assert_eq!(
        core.focus().foreground(),
        Some(kosmo_focus::SessionKey::new(sess.0))
    );
}

#[test]
fn shell_surface_destroy_surface_cascade_and_manager_rebind_snapshot() {
    let mut cfg = ServerConfig::v0_default(Epoch::new(1));
    cfg.output_width = 800;
    cfg.output_height = 480;
    let app_peer = PeerId(10);
    let shell_peer = PeerId(20);
    let pt = PolicyTable::new(cfg.quotas)
        .with_peer(app_peer, SessionRole::APPLICATION, None)
        .with_peer(shell_peer, SessionRole::SHELL, None);
    let mut core = ServerCore::new(cfg, 4, &[], pt, TestShellPolicy::new(800, 480)).unwrap();

    // Open app session with one AppView so ActiveViewChanged has a live active view.
    let app = core.open_session(app_peer).unwrap();
    let _ = establish(&mut core, app);
    send_call_ok(
        &mut core,
        app,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(2),
            version: 1,
        },
        0,
        0,
    );
    send_call_ok(
        &mut core,
        app,
        ObjectId::SESSION,
        Request::CreateAppView {
            queued_before: 0,
            new_id: oid(3),
            version: 1,
            surface: oid(2),
        },
        0,
        0,
    );

    // Open shell session, bind manager, create two ShellSurfaces and one Buffer.
    let shell = core.open_session(shell_peer).unwrap();
    let _ = establish(&mut core, shell);
    send_call_ok(
        &mut core,
        shell,
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: 0x0100,
            version: 1,
            new_id: oid(2),
        },
        0,
        0,
    );
    let initial = drain_decoded_events(&mut core, shell);
    let app_view_id = initial
        .iter()
        .find_map(|(_, e)| match *e {
            Event::Shell(ShellEvent::ViewAppeared {
                view_id,
                role: ShellViewRole::Application,
                ..
            }) => Some(view_id),
            _ => None,
        })
        .expect("app view in initial snapshot");

    send_call_ok(
        &mut core,
        shell,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(3),
            version: 1,
        },
        0,
        0,
    );
    send_call_ok(
        &mut core,
        shell,
        oid(2),
        Request::Shell(ShellRequest::CreateShellSurface {
            queued_before: 0,
            new_id: oid(4),
            version: 1,
            surface: oid(3),
            role: ShellSurfaceRole::StatusBar,
        }),
        0,
        0,
    );
    send_call_ok(
        &mut core,
        shell,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(5),
            version: 1,
        },
        0,
        0,
    );
    send_call_ok(
        &mut core,
        shell,
        oid(2),
        Request::Shell(ShellRequest::CreateShellSurface {
            queued_before: 0,
            new_id: oid(6),
            version: 1,
            surface: oid(5),
            role: ShellSurfaceRole::Overlay,
        }),
        0,
        0,
    );
    send_call_ok(
        &mut core,
        shell,
        ObjectId::SESSION,
        Request::CreateBuffer {
            queued_before: 0,
            new_id: oid(7),
            version: 1,
            width: 8,
            height: 8,
            stride: 32,
            format: PixelFormat::Rgba8Premul,
        },
        1,
        256,
    );
    let created_evts = drain_decoded_events(&mut core, shell);
    let shell_view_ids: Vec<u64> = created_evts
        .iter()
        .filter_map(|(_, e)| match *e {
            Event::Shell(ShellEvent::ViewAppeared {
                view_id,
                role: ShellViewRole::Shell,
                ..
            }) => Some(view_id),
            _ => None,
        })
        .collect();
    assert_eq!(shell_view_ids.len(), 2);
    let (sv1, sv2) = (shell_view_ids[0], shell_view_ids[1]);

    // 1. DestroyManager followed by re-Bind(0x0100) delivers fresh ascending ViewAppeared
    //    snapshot + ActiveViewChanged before Reply::Ok, while existing ShellSurfaces stay live.
    send_queued(
        &mut core,
        shell,
        oid(2),
        Request::Shell(ShellRequest::DestroyManager),
    );
    assert!(drain_decoded_events(&mut core, shell).is_empty());
    send_call_ok(
        &mut core,
        shell,
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 1,
            interface: 0x0100,
            version: 1,
            new_id: oid(8),
        },
        0,
        0,
    );
    let rebind_evts = drain_decoded_events(&mut core, shell);
    assert_eq!(
        rebind_evts,
        vec![
            (
                oid(8),
                Event::Shell(ShellEvent::ViewAppeared {
                    view_id: app_view_id,
                    session_id: app.0,
                    role: ShellViewRole::Application,
                }),
            ),
            (
                oid(8),
                Event::Shell(ShellEvent::ViewAppeared {
                    view_id: sv1,
                    session_id: shell.0,
                    role: ShellViewRole::Shell,
                }),
            ),
            (
                oid(8),
                Event::Shell(ShellEvent::ViewAppeared {
                    view_id: sv2,
                    session_id: shell.0,
                    role: ShellViewRole::Shell,
                }),
            ),
            (
                oid(8),
                Event::Shell(ShellEvent::ActiveViewChanged {
                    view_id: app_view_id,
                    session_id: app.0,
                    focus_gen: core.focus_generation().get(),
                }),
            ),
        ]
    );

    // 2. Surface.Destroy cascades to its attached ShellSurface (oid(5) -> oid(6), sv2).
    send_queued(&mut core, shell, oid(5), Request::SurfaceDestroy);
    let cascade_evts = drain_decoded_events(&mut core, shell);
    assert_eq!(
        cascade_evts,
        vec![(
            oid(8),
            Event::Shell(ShellEvent::ViewDisappeared {
                view_id: sv2,
                session_id: shell.0,
            }),
        )]
    );
    assert_eq!(
        core.session(shell).unwrap().object_table().get(oid(5)),
        None
    );
    assert_eq!(
        core.session(shell).unwrap().object_table().get(oid(6)),
        None
    );
    assert!(core.scene().view(kosmo_scene::ViewKey::new(sv2)).is_none());

    // 3. ShellSurface.Destroy (oid(4), sv1) emits ViewDisappeared and transitions oid(3) to RoleLost.
    send_queued(
        &mut core,
        shell,
        oid(4),
        Request::Shell(ShellRequest::DestroySurface),
    );
    let destroy_evts = drain_decoded_events(&mut core, shell);
    assert_eq!(
        destroy_evts,
        vec![(
            oid(8),
            Event::Shell(ShellEvent::ViewDisappeared {
                view_id: sv1,
                session_id: shell.0,
            }),
        )]
    );
    assert_eq!(
        core.session(shell).unwrap().object_table().get(oid(4)),
        None
    );
    assert!(core.scene().view(kosmo_scene::ViewKey::new(sv1)).is_none());

    // Committing on the RoleLost surface oid(3) triggers Violation(StateViolation) and closes session.
    let bad_commit = encode_req(
        oid(3),
        Request::SurfaceCommit {
            seq: 1,
            buffer: oid(7),
            damage: DamageRectList::new(),
        },
    );
    let step = core.send_request(shell, &bad_commit, 0, 0);
    assert!(step.closed);
    let violation_frame = core.pop_event(shell).expect("violation event");
    assert!(matches!(
        decode_session_evt(&violation_frame),
        Event::Violation {
            reason: ViolationReason::StateViolation,
            ..
        }
    ));
}
