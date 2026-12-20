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

use kosmo_compositor::ViewId;
use kosmo_proto::{
    C_E, CallError, DamageRectList, Direction, Event, InterfaceId, MAX_FRAME, MAX_FRAME_V2,
    Message, ObjectId, OutputTransform, PROTOCOL_MAJOR, QuotaKind, RawDamageRect, ReplyStatus,
    Request, ServerConfig, SessionQuotas, SessionRole, ShellEvent, ShellLayer, ShellRequest,
    ShellStopOutcome, ShellStopScope, ShellSurfaceRole, ShellViewRole, ViolationReason,
    decode_event, decode_with_interface, encode_message,
};
use kosmo_scene::{Layer, OutputConfig, OutputKey, Point, Rect, Size};
use kosmo_server::{
    Accepted, ActivationError, ActivationOutcome, Call, CommitId, ConnId, CopyFault, CopySource,
    DeviceEpoch, DeviceError, DisplayCapabilities, DisplayDevice, DisplayEvent, DisplayInfo,
    DisplayMode, HostPartsMut, InputDevice, InputDeviceInfo, InputEvent, InputKind, LayoutHint,
    MAX_RESERVED_SHELL_EVENTS, NavigationAction, NoopPolicy, OutputId, OutputInfo, PanelPower,
    PeerId, PixelFormatSet, PolicyDecision, PolicyEvent, PolicyGlobalKey, PolicyLayer,
    PolicyOutputId, PolicyRect, PolicyRole, PolicySessionId, PolicyTable, PolicyViewId, Scanout,
    ScanoutId, ScanoutRect, ServerCore, ServerHost, ServerLoop, ServerLoopConfig, ServerSessionId,
    ServerWaitEnd, SessionTransport, StopError, StopId, StopPort, StopProgress, StopRejected,
    StopReport, StopRequest, StopScope, TransformSet, TransportError, WindowPolicy,
};
use kosmo_types::{
    Epoch, FocusGen, HidUsage, InputRecord, KeyAction, KeyEvent, KeyMeaning, ModSet, MonoTime,
    PixelFormat,
};
use kosmo_wm::{FullscreenPolicy, PageLayoutSpec, PageSplit};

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

fn establish_version<P: WindowPolicy>(
    core: &mut ServerCore<P>,
    sess: ServerSessionId,
    session_version: u32,
) -> Event {
    let hello = encode_req(
        ObjectId::SESSION,
        Request::Hello {
            queued_before: 0,
            major: PROTOCOL_MAJOR,
            session_version,
        },
    );
    let step = core.send_request(sess, &hello, 0, 0);
    assert!(!step.closed);
    decode_session_evt(&step.reply.expect("Welcome reply"))
}

fn send_expect_violation<P: WindowPolicy>(
    core: &mut ServerCore<P>,
    sess: ServerSessionId,
    frame: &[u8],
    expected: ViolationReason,
    label: &str,
) {
    let step = core.send_request(sess, frame, 0, 0);
    assert!(step.closed, "{label}: session must close on violation");
    let mut found = None;
    while let Some(ev_frame) = core.pop_event(sess) {
        if let Ok((_, Message::Event(Event::Violation { reason, .. }))) =
            decode_with_interface(&ev_frame, InterfaceId::Session, 2, Direction::Event)
        {
            found = Some(reason);
        }
    }
    assert_eq!(
        found,
        Some(expected),
        "{label}: expected Violation({expected:?}), got {found:?}"
    );
}

fn raw_wire_frame(object: u32, opcode: u16, words: &[u32]) -> Vec<u8> {
    let total_len = 8 + words.len() * 4;
    let mut out = Vec::with_capacity(total_len);
    out.extend_from_slice(&object.to_le_bytes());
    out.extend_from_slice(&opcode.to_le_bytes());
    out.extend_from_slice(&u16::try_from(total_len).unwrap().to_le_bytes());
    for &w in words {
        out.extend_from_slice(&w.to_le_bytes());
    }
    out
}

fn v2_server_with_reserved(
    reserved_h: u32,
) -> (
    ServerCore<FullscreenPolicy>,
    ServerSessionId,
    ServerSessionId,
    ServerSessionId,
) {
    let mut cfg = ServerConfig::v0_v2(Epoch::new(1));
    cfg.output_width = 800;
    cfg.output_height = 480;
    let pt = PolicyTable::new(cfg.quotas)
        .with_peer(PeerId(1), SessionRole::APPLICATION, None)
        .with_peer(PeerId(2), SessionRole::APPLICATION, None)
        .with_peer(PeerId(3), SessionRole::SHELL, None);
    let out_cfg = if reserved_h > 0 {
        OutputConfig::new(Size::new(800, 480), Some(Rect::new(0, 0, 800, reserved_h)))
    } else {
        OutputConfig::unreserved(Size::new(800, 480))
    };
    let policy = FullscreenPolicy::new(800, 480).with_trusted_reserved_height(reserved_h);
    let mut core =
        ServerCore::new_with_output_configs(cfg, &[out_cfg], 8, &[], pt, policy).unwrap();
    let app1 = core.open_session(PeerId(1)).unwrap();
    let app2 = core.open_session(PeerId(2)).unwrap();
    let shell = core.open_session(PeerId(3)).unwrap();
    let _ = establish_version(&mut core, app1, 2);
    let _ = establish_version(&mut core, app2, 2);
    let _ = establish_version(&mut core, shell, 2);
    (core, app1, app2, shell)
}

#[test]
fn shell_v2_visibility_toggle_hides_and_restores() {
    let (mut core, app1, _app2, shell) = v2_server_with_reserved(24);
    send_call_ok(
        &mut core,
        app1,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(2),
            version: 2,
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
            version: 2,
            surface: oid(2),
        },
        0,
        0,
    );
    send_call_ok(
        &mut core,
        shell,
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: InterfaceId::ShellManager.number(),
            version: 2,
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
            version: 2,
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
            version: 2,
            surface: oid(3),
            role: ShellSurfaceRole::Overlay,
        }),
        0,
        0,
    );
    send_call_ok(
        &mut core,
        shell,
        oid(4),
        Request::Shell(ShellRequest::SetPlacementV2 {
            queued_before: 0,
            layer: ShellLayer::Overlay,
            x: 100,
            y: 40,
            width: 200,
            height: 120,
            output_id: 0,
        }),
        0,
        0,
    );
    let _ = core.take_scene_dirty_outputs();
    let overlay_vk = kosmo_scene::ViewKey::new(2);
    let app_vk = kosmo_scene::ViewKey::new(1);
    assert_eq!(core.scene().is_visible(overlay_vk), Some(true));
    assert_eq!(
        core.scene()
            .hit_test(OutputKey::new(0), Point::new(150, 80)),
        Some(overlay_vk)
    );

    // Hide overlay: removed from scene & hit tests, placement and stacking slot preserved, output dirtied.
    send_call_ok(
        &mut core,
        shell,
        oid(4),
        Request::Shell(ShellRequest::SetVisible {
            queued_before: 0,
            visible: false,
        }),
        0,
        0,
    );
    assert_eq!(core.scene().is_visible(overlay_vk), Some(false));
    assert!(core.scene().view(overlay_vk).unwrap().placement.is_some());
    assert_eq!(
        core.scene()
            .stacking_order(OutputKey::new(0), Layer::Overlay),
        Some(&[overlay_vk][..])
    );
    assert!(
        !core
            .scene()
            .scene(OutputKey::new(0))
            .any(|p| p.view == overlay_vk)
    );
    assert_eq!(
        core.scene()
            .hit_test(OutputKey::new(0), Point::new(150, 80)),
        Some(app_vk)
    );
    assert!(core.take_scene_dirty_outputs().contains(&OutputKey::new(0)));

    // Restore visibility: returns to scene & hit test without re-placing.
    send_call_ok(
        &mut core,
        shell,
        oid(4),
        Request::Shell(ShellRequest::SetVisible {
            queued_before: 0,
            visible: true,
        }),
        0,
        0,
    );
    assert_eq!(core.scene().is_visible(overlay_vk), Some(true));
    assert!(
        core.scene()
            .scene(OutputKey::new(0))
            .any(|p| p.view == overlay_vk)
    );
    assert_eq!(
        core.scene()
            .hit_test(OutputKey::new(0), Point::new(150, 80)),
        Some(overlay_vk)
    );
    assert!(core.take_scene_dirty_outputs().contains(&OutputKey::new(0)));
}

#[test]
fn shell_v2_visibility_negatives() {
    // 1. ShellSurface v1 sending SetVisible -> UnknownOperation + close.
    let (mut core, _app1, _app2, shell) = v2_server_with_reserved(0);
    send_call_ok(
        &mut core,
        shell,
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: InterfaceId::ShellManager.number(),
            version: 2,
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
            version: 2,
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
    let set_vis_v1 = encode_req(
        oid(4),
        Request::Shell(ShellRequest::SetVisible {
            queued_before: 0,
            visible: false,
        }),
    );
    send_expect_violation(
        &mut core,
        shell,
        &set_vis_v1,
        ViolationReason::UnknownOperation,
        "SetVisible on ShellSurface v1",
    );

    // 2. Non-shell target (Surface / Buffer) -> protocol violation + close;
    //    wrong object kind argument to CreateShellSurface -> WrongKind;
    //    destroyed ShellSurface -> UnknownObject.
    let (mut core2, _a1, _a2, shell2) = v2_server_with_reserved(0);
    send_call_ok(
        &mut core2,
        shell2,
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: InterfaceId::ShellManager.number(),
            version: 2,
            new_id: oid(2),
        },
        0,
        0,
    );
    send_call_ok(
        &mut core2,
        shell2,
        ObjectId::SESSION,
        Request::CreateBuffer {
            queued_before: 0,
            new_id: oid(3),
            version: 1,
            width: 8,
            height: 8,
            stride: 32,
            format: PixelFormat::Rgba8Premul,
        },
        1,
        256,
    );
    let set_vis_on_buf = encode_req(
        oid(3),
        Request::Shell(ShellRequest::SetVisible {
            queued_before: 0,
            visible: false,
        }),
    );
    send_expect_violation(
        &mut core2,
        shell2,
        &set_vis_on_buf,
        ViolationReason::UnknownOperation,
        "SetVisible sent to Buffer object",
    );

    let (mut core2b, _a1b, _a2b, shell2b) = v2_server_with_reserved(0);
    send_call_ok(
        &mut core2b,
        shell2b,
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: InterfaceId::ShellManager.number(),
            version: 2,
            new_id: oid(2),
        },
        0,
        0,
    );
    send_call_ok(
        &mut core2b,
        shell2b,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(3),
            version: 2,
        },
        0,
        0,
    );
    // Surface has opcode 3 (CommitV2) with incompatible payload -> protocol violation + close.
    let set_vis_on_surf = encode_req(
        oid(3),
        Request::Shell(ShellRequest::SetVisible {
            queued_before: 0,
            visible: false,
        }),
    );
    send_expect_violation(
        &mut core2b,
        shell2b,
        &set_vis_on_surf,
        ViolationReason::OutOfRange,
        "SetVisible wire frame sent to Surface object",
    );

    let (mut core2c, _a1c, _a2c, shell2c) = v2_server_with_reserved(0);
    send_call_ok(
        &mut core2c,
        shell2c,
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: InterfaceId::ShellManager.number(),
            version: 2,
            new_id: oid(2),
        },
        0,
        0,
    );
    let wrong_surface_arg = encode_req(
        oid(2),
        Request::Shell(ShellRequest::CreateShellSurface {
            queued_before: 0,
            new_id: oid(3),
            version: 2,
            surface: oid(2),
            role: ShellSurfaceRole::Overlay,
        }),
    );
    send_expect_violation(
        &mut core2c,
        shell2c,
        &wrong_surface_arg,
        ViolationReason::WrongKind,
        "CreateShellSurface with ShellManager as surface argument",
    );

    let (mut core3, app3, _a2, shell3) = v2_server_with_reserved(0);
    send_call_ok(
        &mut core3,
        app3,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(2),
            version: 2,
        },
        0,
        0,
    );
    send_call_ok(
        &mut core3,
        app3,
        ObjectId::SESSION,
        Request::CreateAppView {
            queued_before: 0,
            new_id: oid(3),
            version: 2,
            surface: oid(2),
        },
        0,
        0,
    );
    send_call_ok(
        &mut core3,
        shell3,
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: InterfaceId::ShellManager.number(),
            version: 2,
            new_id: oid(2),
        },
        0,
        0,
    );
    send_call_ok(
        &mut core3,
        shell3,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(3),
            version: 2,
        },
        0,
        0,
    );
    send_call_ok(
        &mut core3,
        shell3,
        oid(2),
        Request::Shell(ShellRequest::CreateShellSurface {
            queued_before: 0,
            new_id: oid(4),
            version: 2,
            surface: oid(3),
            role: ShellSurfaceRole::Overlay,
        }),
        0,
        0,
    );
    // Focus shell overlay, then hide it -> focus returns to app3 and hidden shell cannot be re-focused.
    send_call_ok(
        &mut core3,
        shell3,
        oid(2),
        Request::Shell(ShellRequest::FocusView {
            queued_before: 0,
            view_id: 2,
        }),
        0,
        0,
    );
    assert_eq!(core3.focus_holder(), Some(kosmo_focus::ViewKey::new(2)));
    send_call_ok(
        &mut core3,
        shell3,
        oid(4),
        Request::Shell(ShellRequest::SetVisible {
            queued_before: 0,
            visible: false,
        }),
        0,
        0,
    );
    assert_eq!(core3.focus_holder(), Some(kosmo_focus::ViewKey::new(1)));
    send_call_err(
        &mut core3,
        shell3,
        oid(2),
        Request::Shell(ShellRequest::FocusView {
            queued_before: 0,
            view_id: 2,
        }),
        0,
        0,
        CallError::InvalidArgument,
        0,
    );
    // Destroy ShellSurface then send SetVisible -> UnknownObject.
    send_queued(
        &mut core3,
        shell3,
        oid(4),
        Request::Shell(ShellRequest::DestroySurface),
    );
    let set_vis_dead = encode_req(
        oid(4),
        Request::Shell(ShellRequest::SetVisible {
            queued_before: 1,
            visible: true,
        }),
    );
    send_expect_violation(
        &mut core3,
        shell3,
        &set_vis_dead,
        ViolationReason::UnknownObject,
        "SetVisible on destroyed ShellSurface",
    );
}

#[test]
fn shell_v2_layer_placement_and_switch() {
    let (mut core, _app1, _app2, shell) = v2_server_with_reserved(24);
    send_call_ok(
        &mut core,
        shell,
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: InterfaceId::ShellManager.number(),
            version: 2,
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
            version: 2,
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
            version: 2,
            surface: oid(3),
            role: ShellSurfaceRole::Overlay,
        }),
        0,
        0,
    );
    let _ = drain_decoded_events(&mut core, shell);

    // Overlay private copy starts fully transparent ([0, 0, 0, 0]).
    let ov_copy = core
        .private_copies()
        .get(kosmo_compositor::ViewId::new(1))
        .expect("overlay private copy");
    assert_eq!(&ov_copy.bytes()[..4], &[0, 0, 0, 0]);

    let vk = kosmo_scene::ViewKey::new(1);
    for (shell_layer, scene_layer, y, h) in [
        (ShellLayer::Background, Layer::Background, 24_u32, 456_u32),
        (ShellLayer::Shell, Layer::Shell, 24_u32, 32_u32),
        (ShellLayer::Overlay, Layer::Overlay, 60_u32, 100_u32),
    ] {
        let _ = core.take_scene_dirty_outputs();
        send_call_ok(
            &mut core,
            shell,
            oid(4),
            Request::Shell(ShellRequest::SetPlacementV2 {
                queued_before: 0,
                layer: shell_layer,
                x: 0,
                y,
                width: 800,
                height: h,
                output_id: 0,
            }),
            0,
            0,
        );
        let placed = core.scene().view(vk).unwrap().placement.unwrap();
        assert_eq!(placed.layer, scene_layer);
        assert_eq!(placed.rect, Rect::new(0, y, 800, h));
        assert!(core.take_scene_dirty_outputs().contains(&OutputKey::new(0)));
        let evts = drain_decoded_events(&mut core, shell);
        assert_eq!(
            evts,
            vec![(
                oid(4),
                Event::Shell(ShellEvent::Configure {
                    width: 800,
                    height: h,
                })
            )]
        );
    }

    // Switch layers in-place using SetLayer across Background -> Shell -> Overlay.
    for (shell_layer, scene_layer) in [
        (ShellLayer::Background, Layer::Background),
        (ShellLayer::Shell, Layer::Shell),
        (ShellLayer::Overlay, Layer::Overlay),
    ] {
        let _ = core.take_scene_dirty_outputs();
        send_call_ok(
            &mut core,
            shell,
            oid(4),
            Request::Shell(ShellRequest::SetLayer {
                queued_before: 0,
                layer: shell_layer,
            }),
            0,
            0,
        );
        assert_eq!(
            core.scene().view(vk).unwrap().placement.unwrap().layer,
            scene_layer
        );
        assert!(core.take_scene_dirty_outputs().contains(&OutputKey::new(0)));
    }

    // Logical output add and remove from shell v2 succeed with monotonic IDs and clean state.
    let add_step = core.send_request(
        shell,
        &encode_req(
            oid(2),
            Request::Shell(ShellRequest::AddLogicalOutput {
                queued_before: 0,
                x: 800,
                y: 0,
                width: 800,
                height: 480,
                transform: OutputTransform::Normal,
                scale_num: 1,
                scale_den: 1,
            }),
        ),
        0,
        0,
    );
    assert!(!add_step.closed);
    assert_eq!(
        decode_session_evt(&add_step.reply.expect("AddLogicalOutput reply")),
        Event::Reply {
            status: ReplyStatus::Ok,
            detail: 1,
        }
    );
    assert_eq!(core.logical_outputs().len(), 2);
    send_call_ok(
        &mut core,
        shell,
        oid(2),
        Request::Shell(ShellRequest::RemoveLogicalOutput {
            queued_before: 0,
            output_id: 1,
        }),
        0,
        0,
    );
    assert_eq!(core.logical_outputs().len(), 1);
    assert!(!core.session_is_closed(shell));
}

#[test]
fn shell_v2_layer_and_placement_negatives() {
    let mut cfg = ServerConfig::v0_v2(Epoch::new(1));
    cfg.output_width = 800;
    cfg.output_height = 480;
    let pt = PolicyTable::new(cfg.quotas).with_peer(PeerId(3), SessionRole::SHELL, None);
    let out_cfg = OutputConfig::new(Size::new(800, 480), Some(Rect::new(0, 0, 800, 24)));
    // Use NoopPolicy so newly created ShellSurface starts unplaced for SetLayer-unplaced check.
    let mut core =
        ServerCore::new_with_output_configs(cfg, &[out_cfg], 4, &[], pt, NoopPolicy).unwrap();
    let shell = core.open_session(PeerId(3)).unwrap();
    let _ = establish_version(&mut core, shell, 2);
    send_call_ok(
        &mut core,
        shell,
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: InterfaceId::ShellManager.number(),
            version: 2,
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
            version: 2,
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
            version: 2,
            surface: oid(3),
            role: ShellSurfaceRole::Overlay,
        }),
        0,
        0,
    );

    // Unplaced SetLayer returns InvalidArgument without closing session.
    send_call_err(
        &mut core,
        shell,
        oid(4),
        Request::Shell(ShellRequest::SetLayer {
            queued_before: 0,
            layer: ShellLayer::Overlay,
        }),
        0,
        0,
        CallError::InvalidArgument,
        0,
    );

    // Place cleanly first.
    send_call_ok(
        &mut core,
        shell,
        oid(4),
        Request::Shell(ShellRequest::SetPlacementV2 {
            queued_before: 0,
            layer: ShellLayer::Overlay,
            x: 0,
            y: 24,
            width: 800,
            height: 40,
            output_id: 0,
        }),
        0,
        0,
    );

    // Application and Trusted denied on both SetPlacementV2 and SetLayer.
    for forbidden in [ShellLayer::Application, ShellLayer::Trusted] {
        send_call_err(
            &mut core,
            shell,
            oid(4),
            Request::Shell(ShellRequest::SetPlacementV2 {
                queued_before: 0,
                layer: forbidden,
                x: 0,
                y: 24,
                width: 800,
                height: 40,
                output_id: 0,
            }),
            0,
            0,
            CallError::PermissionDenied,
            u32::from(InterfaceId::ShellSurface.number()),
        );
        send_call_err(
            &mut core,
            shell,
            oid(4),
            Request::Shell(ShellRequest::SetLayer {
                queued_before: 0,
                layer: forbidden,
            }),
            0,
            0,
            CallError::PermissionDenied,
            u32::from(InterfaceId::ShellSurface.number()),
        );
    }

    // Reserved area overlap and unknown output_id rejected with InvalidArgument.
    send_call_err(
        &mut core,
        shell,
        oid(4),
        Request::Shell(ShellRequest::SetPlacementV2 {
            queued_before: 0,
            layer: ShellLayer::Overlay,
            x: 0,
            y: 0,
            width: 800,
            height: 40,
            output_id: 0,
        }),
        0,
        0,
        CallError::InvalidArgument,
        0,
    );
    send_call_err(
        &mut core,
        shell,
        oid(4),
        Request::Shell(ShellRequest::SetPlacementV2 {
            queued_before: 0,
            layer: ShellLayer::Overlay,
            x: 0,
            y: 24,
            width: 800,
            height: 40,
            output_id: 7,
        }),
        0,
        0,
        CallError::InvalidArgument,
        0,
    );

    // ShellSurface v1 still rejects Overlay / Background with PermissionDenied.
    send_call_ok(
        &mut core,
        shell,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(5),
            version: 2,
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
            role: ShellSurfaceRole::StatusBar,
        }),
        0,
        0,
    );
    for denied_v1 in [ShellLayer::Overlay, ShellLayer::Background] {
        send_call_err(
            &mut core,
            shell,
            oid(6),
            Request::Shell(ShellRequest::SetPlacement {
                queued_before: 0,
                layer: denied_v1,
                x: 0,
                y: 24,
                width: 800,
                height: 24,
            }),
            0,
            0,
            CallError::PermissionDenied,
            u32::from(InterfaceId::ShellSurface.number()),
        );
    }
    assert!(!core.session_is_closed(shell));
}

#[test]
fn shell_v2_focus_view_transfers_focus() {
    let (mut core, app1, app2, shell) = v2_server_with_reserved(0);
    for sess in [app1, app2] {
        send_call_ok(
            &mut core,
            sess,
            ObjectId::SESSION,
            Request::Bind {
                queued_before: 0,
                interface: InterfaceId::Seat.number(),
                version: 2,
                new_id: oid(2),
            },
            0,
            0,
        );
        send_call_ok(
            &mut core,
            sess,
            oid(2),
            Request::SeatGetKeyboard {
                queued_before: 0,
                new_id: oid(3),
                version: 2,
            },
            0,
            0,
        );
        send_call_ok(
            &mut core,
            sess,
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 0,
                new_id: oid(4),
                version: 2,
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
                new_id: oid(5),
                version: 2,
                surface: oid(4),
            },
            0,
            0,
        );
    }
    send_call_ok(
        &mut core,
        shell,
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: InterfaceId::ShellManager.number(),
            version: 2,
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
            version: 2,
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
            version: 2,
            surface: oid(3),
            role: ShellSurfaceRole::Overlay,
        }),
        0,
        0,
    );
    let _ = drain_decoded_events(&mut core, app1);
    let _ = drain_decoded_events(&mut core, app2);
    let _ = drain_decoded_events(&mut core, shell);

    // Hold a key on currently focused app2 (view 2) before shell transfers focus to app1 (view 1).
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(2)));
    let press_a = KeyEvent {
        usage: HidUsage::new(0x07, 0x04),
        meaning: KeyMeaning::Char('a'),
        mods: ModSet::EMPTY,
        action: KeyAction::Press,
        time: MonoTime::from_nanos(10_000),
        synthetic: false,
    };
    core.send_key(press_a);
    let _ = drain_decoded_events(&mut core, app2);

    let gen_before = core.focus_generation().get();
    send_call_ok(
        &mut core,
        shell,
        oid(2),
        Request::Shell(ShellRequest::FocusView {
            queued_before: 0,
            view_id: 1,
        }),
        0,
        0,
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(1)));
    assert!(core.focus_generation().get() > gen_before);
    assert_eq!(
        core.focus().foreground(),
        Some(kosmo_focus::SessionKey::new(app1.0))
    );

    let app2_evts = drain_decoded_events(&mut core, app2);
    assert!(app2_evts.iter().any(|(_, e)| matches!(
        e,
        Event::KeyboardKeyV2 {
            event: KeyEvent {
                action: KeyAction::Release,
                synthetic: true,
                ..
            },
            ..
        }
    )));
    assert!(
        app2_evts
            .iter()
            .any(|(_, e)| matches!(e, Event::KeyboardLeave { .. }))
    );

    let app1_evts = drain_decoded_events(&mut core, app1);
    assert!(
        app1_evts
            .iter()
            .any(|(_, e)| matches!(e, Event::KeyboardEnter { .. }))
    );

    let shell_evts = drain_decoded_events(&mut core, shell);
    assert!(shell_evts.iter().any(|(_, e)| matches!(
        e,
        Event::Shell(ShellEvent::ActiveViewChanged {
            view_id: 1,
            session_id,
            ..
        }) if *session_id == app1.0
    )));

    // Shell can also transfer focus to its own visible Overlay (view 3) without overwriting foreground app.
    send_call_ok(
        &mut core,
        shell,
        oid(2),
        Request::Shell(ShellRequest::FocusView {
            queued_before: 0,
            view_id: 3,
        }),
        0,
        0,
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(3)));
    assert_eq!(
        core.focus().foreground(),
        Some(kosmo_focus::SessionKey::new(app1.0))
    );

    // ServerCore activation token wiring: focus back to app1, issue token for app2, consume fresh vs stale.
    send_call_ok(
        &mut core,
        shell,
        oid(2),
        Request::Shell(ShellRequest::FocusView {
            queued_before: 0,
            view_id: 1,
        }),
        0,
        0,
    );
    let tok = core
        .issue_activation_token(app1, 2, MonoTime::from_nanos(20_000))
        .expect("focused app1 issues activation token for view 2");
    let stale_tok = core
        .issue_activation_token(app1, 2, MonoTime::from_nanos(20_000))
        .expect("second token for stale check");
    assert_eq!(
        core.consume_activation_token(tok, 2, MonoTime::from_nanos(30_000)),
        ActivationOutcome::FocusGranted {
            target_view: 2,
            target_session: app2,
        }
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(2)));
    assert_eq!(
        core.consume_activation_token(stale_tok, 2, MonoTime::from_nanos(35_000)),
        ActivationOutcome::HighlightOnly(ActivationError::StaleGeneration)
    );

    // ServerCore activation TTL expiry + explicit revocation checks.
    core.set_activation_ttl_ns(500);
    let exp_tok = core
        .issue_activation_token(app2, 1, MonoTime::from_nanos(40_000))
        .expect("focused app2 issues short-TTL token");
    assert_eq!(core.activation_tracker().live_count(), 1);
    assert_eq!(
        core.consume_activation_token(exp_tok, 1, MonoTime::from_nanos(40_501)),
        ActivationOutcome::HighlightOnly(ActivationError::Expired)
    );
    assert_eq!(core.activation_tracker().live_count(), 0);
    let rev_tok = core
        .issue_activation_token(app2, 1, MonoTime::from_nanos(50_000))
        .expect("focused app2 issues revocable token");
    assert!(core.revoke_activation_token(rev_tok));
    assert!(!core.revoke_activation_token(rev_tok));
    assert_eq!(
        core.consume_activation_token(rev_tok, 1, MonoTime::from_nanos(50_100)),
        ActivationOutcome::HighlightOnly(ActivationError::AlreadyUsed)
    );

    // Demoting a focused shell overlay to Background or closing the shell session restores focus to app2.
    send_call_ok(
        &mut core,
        shell,
        oid(2),
        Request::Shell(ShellRequest::FocusView {
            queued_before: 0,
            view_id: 3,
        }),
        0,
        0,
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(3)));
    send_call_ok(
        &mut core,
        shell,
        oid(4),
        Request::Shell(ShellRequest::SetLayer {
            queued_before: 0,
            layer: ShellLayer::Background,
        }),
        0,
        0,
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(2)));
    send_call_ok(
        &mut core,
        shell,
        oid(4),
        Request::Shell(ShellRequest::SetLayer {
            queued_before: 0,
            layer: ShellLayer::Overlay,
        }),
        0,
        0,
    );
    send_call_ok(
        &mut core,
        shell,
        oid(2),
        Request::Shell(ShellRequest::FocusView {
            queued_before: 0,
            view_id: 3,
        }),
        0,
        0,
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(3)));
    core.close_session(shell);
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(2)));
    assert!(!core.session_is_closed(app1));
    assert!(!core.session_is_closed(app2));
}

#[test]
fn shell_v2_focus_view_negatives() {
    let (mut core, app1, _app2, shell) = v2_server_with_reserved(0);
    send_call_ok(
        &mut core,
        app1,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(2),
            version: 2,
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
            version: 2,
            surface: oid(2),
        },
        0,
        0,
    );
    send_call_ok(
        &mut core,
        shell,
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: InterfaceId::ShellManager.number(),
            version: 2,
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
            version: 2,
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
            version: 2,
            surface: oid(3),
            role: ShellSurfaceRole::Overlay,
        }),
        0,
        0,
    );
    send_call_ok(
        &mut core,
        shell,
        oid(4),
        Request::Shell(ShellRequest::SetVisible {
            queued_before: 0,
            visible: false,
        }),
        0,
        0,
    );

    // Unknown view and hidden shell view -> InvalidArgument without closing session.
    send_call_err(
        &mut core,
        shell,
        oid(2),
        Request::Shell(ShellRequest::FocusView {
            queued_before: 0,
            view_id: 9999,
        }),
        0,
        0,
        CallError::InvalidArgument,
        0,
    );
    send_call_err(
        &mut core,
        shell,
        oid(2),
        Request::Shell(ShellRequest::FocusView {
            queued_before: 0,
            view_id: 2,
        }),
        0,
        0,
        CallError::InvalidArgument,
        0,
    );

    // Background-role shell surface and Overlay demoted to Background layer cannot receive focus.
    send_call_ok(
        &mut core,
        shell,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(5),
            version: 2,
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
            version: 2,
            surface: oid(5),
            role: ShellSurfaceRole::Background,
        }),
        0,
        0,
    );
    send_call_err(
        &mut core,
        shell,
        oid(2),
        Request::Shell(ShellRequest::FocusView {
            queued_before: 0,
            view_id: 3,
        }),
        0,
        0,
        CallError::InvalidArgument,
        0,
    );

    // Stale FocusGen rejected directly by kosmo_focus::Input::ShellFocusTransfer.
    send_call_ok(
        &mut core,
        shell,
        oid(4),
        Request::Shell(ShellRequest::SetVisible {
            queued_before: 0,
            visible: true,
        }),
        0,
        0,
    );
    send_call_ok(
        &mut core,
        shell,
        oid(4),
        Request::Shell(ShellRequest::SetLayer {
            queued_before: 0,
            layer: ShellLayer::Background,
        }),
        0,
        0,
    );
    send_call_err(
        &mut core,
        shell,
        oid(2),
        Request::Shell(ShellRequest::FocusView {
            queued_before: 0,
            view_id: 2,
        }),
        0,
        0,
        CallError::InvalidArgument,
        0,
    );
    send_call_ok(
        &mut core,
        shell,
        oid(4),
        Request::Shell(ShellRequest::SetLayer {
            queued_before: 0,
            layer: ShellLayer::Overlay,
        }),
        0,
        0,
    );
    let stale_gen = FocusGen::new(core.focus_generation().get().saturating_sub(1));
    assert_eq!(
        core.transfer_focus_from_shell(2, stale_gen),
        Err(kosmo_focus::Rejection::GenerationNotCurrent)
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(1)));

    // view_id == 0 triggers OutOfRange violation and closes session.
    let zero_view = raw_wire_frame(oid(2).get(), 4, &[0, 0, 0, 0]);
    send_expect_violation(
        &mut core,
        shell,
        &zero_view,
        ViolationReason::OutOfRange,
        "FocusView view_id == 0",
    );

    // v1 ShellManager sending FocusView triggers UnknownOperation violation.
    let (mut core_v1, _a1, _a2, shell_v1) = v2_server_with_reserved(0);
    send_call_ok(
        &mut core_v1,
        shell_v1,
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: InterfaceId::ShellManager.number(),
            version: 1,
            new_id: oid(2),
        },
        0,
        0,
    );
    let focus_on_v1 = encode_req(
        oid(2),
        Request::Shell(ShellRequest::FocusView {
            queued_before: 0,
            view_id: 1,
        }),
    );
    send_expect_violation(
        &mut core_v1,
        shell_v1,
        &focus_on_v1,
        ViolationReason::UnknownOperation,
        "FocusView on ShellManager v1",
    );
}

#[test]
fn shell_v2_reports_lifecycle_dialog_and_overflow() {
    let (mut core, app1, _app2, shell) = v2_server_with_reserved(0);
    core.set_view_unresponsive_timeout_ns(1_000_000);
    send_call_ok(
        &mut core,
        shell,
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: InterfaceId::ShellManager.number(),
            version: 2,
            new_id: oid(2),
        },
        0,
        0,
    );
    send_call_ok(
        &mut core,
        app1,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(2),
            version: 2,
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
            version: 2,
            surface: oid(2),
        },
        0,
        0,
    );
    send_call_ok(
        &mut core,
        app1,
        ObjectId::SESSION,
        Request::CreateBuffer {
            queued_before: 0,
            new_id: oid(4),
            version: 1,
            width: 8,
            height: 8,
            stride: 32,
            format: PixelFormat::Rgba8Premul,
        },
        1,
        256,
    );
    send_call_ok(
        &mut core,
        shell,
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: InterfaceId::Seat.number(),
            version: 1,
            new_id: oid(3),
        },
        0,
        0,
    );
    send_call_ok(
        &mut core,
        shell,
        oid(3),
        Request::SeatGetKeyboard {
            queued_before: 0,
            new_id: oid(4),
            version: 1,
        },
        0,
        0,
    );
    let _ = drain_decoded_events(&mut core, shell);

    // Fill shell ordinary queue (C_E = 64), acknowledge one ping so the pending-ping cap
    // does not short-circuit before `enqueue_ordinary`, then push the 65th ping to enter
    // true outbound ordinary-queue overflow before triggering all 4 v2 shell reports.
    for _ in 0..C_E {
        assert!(core.send_ping(shell));
    }
    send_queued(
        &mut core,
        shell,
        ObjectId::SESSION,
        Request::Pong { serial: 1 },
    );
    assert!(!core.send_ping(shell));
    assert!(core.is_session_in_overflow(shell));

    // 1. ViewReady on first latched commit.
    send_queued(
        &mut core,
        app1,
        oid(2),
        Request::SurfaceCommitV2 {
            seq: 1,
            buffer: oid(4),
            damage: DamageRectList::new(),
            trace: 0,
        },
    );
    assert!(core.latch_and_complete(app1, oid(2)));

    // 2. ViewUnresponsive on timed ping timeout.
    assert!(core.send_ping_at(app1, MonoTime::from_nanos(100_000)));
    let app_evts = drain_decoded_events(&mut core, app1);
    let ping_serial = app_evts
        .iter()
        .find_map(|(_, e)| match *e {
            Event::Ping { serial } => Some(serial),
            _ => None,
        })
        .expect("app Ping serial");
    assert_eq!(
        core.refresh_view_liveness(MonoTime::from_nanos(2_000_000)),
        1
    );

    // 3. ViewRecovered on valid Pong.
    send_queued(
        &mut core,
        app1,
        ObjectId::SESSION,
        Request::Pong {
            serial: ping_serial,
        },
    );

    // 4. AppDialogRequested on CreateDialog (queued_before = 2: Commit + Pong).
    send_call_ok(
        &mut core,
        app1,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 2,
            new_id: oid(5),
            version: 2,
        },
        0,
        0,
    );
    send_call_ok(
        &mut core,
        app1,
        ObjectId::SESSION,
        Request::CreateDialog {
            queued_before: 2,
            new_id: oid(6),
            version: 2,
            surface: oid(5),
            parent: oid(3).get(),
            modal: true,
        },
        0,
        0,
    );

    let shell_evts = drain_decoded_events(&mut core, shell);
    assert!(shell_evts.contains(&(oid(4), Event::KeyboardOverflow)));
    assert!(shell_evts.contains(&(
        oid(2),
        Event::Shell(ShellEvent::ViewReady {
            view_id: 1,
            session_id: app1.0,
        })
    )));
    assert!(shell_evts.contains(&(
        oid(2),
        Event::Shell(ShellEvent::ViewUnresponsive {
            view_id: 1,
            session_id: app1.0,
        })
    )));
    assert!(shell_evts.contains(&(
        oid(2),
        Event::Shell(ShellEvent::ViewRecovered {
            view_id: 1,
            session_id: app1.0,
        })
    )));
    assert!(shell_evts.contains(&(
        oid(2),
        Event::Shell(ShellEvent::AppDialogRequested {
            view_id: 2,
            session_id: app1.0,
            parent_view_id: 1,
            modal: true,
        })
    )));
}

#[test]
fn shell_v2_reports_v1_compat_and_dedup_negatives() {
    // Part A: ShellManager v1 receives ZERO v2-only reports across full lifecycle.
    let (mut core, app1, app2, shell) = v2_server_with_reserved(0);
    core.set_view_unresponsive_timeout_ns(1_000_000);
    send_call_ok(
        &mut core,
        shell,
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: InterfaceId::ShellManager.number(),
            version: 1,
            new_id: oid(2),
        },
        0,
        0,
    );
    send_call_ok(
        &mut core,
        app1,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(2),
            version: 2,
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
            version: 2,
            surface: oid(2),
        },
        0,
        0,
    );
    send_call_ok(
        &mut core,
        app1,
        ObjectId::SESSION,
        Request::CreateBuffer {
            queued_before: 0,
            new_id: oid(4),
            version: 1,
            width: 8,
            height: 8,
            stride: 32,
            format: PixelFormat::Rgba8Premul,
        },
        1,
        256,
    );
    let _ = drain_decoded_events(&mut core, shell);

    send_queued(
        &mut core,
        app1,
        oid(2),
        Request::SurfaceCommitV2 {
            seq: 1,
            buffer: oid(4),
            damage: DamageRectList::new(),
            trace: 0,
        },
    );
    assert!(core.latch_and_complete(app1, oid(2)));
    assert!(core.send_ping_at(app1, MonoTime::from_nanos(100_000)));
    let app_evts = drain_decoded_events(&mut core, app1);
    let serial = app_evts
        .iter()
        .find_map(|(_, e)| match *e {
            Event::Ping { serial } => Some(serial),
            _ => None,
        })
        .unwrap();
    let _ = core.refresh_view_liveness(MonoTime::from_nanos(2_000_000));
    send_queued(&mut core, app1, ObjectId::SESSION, Request::Pong { serial });
    send_call_ok(
        &mut core,
        app1,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 2,
            new_id: oid(5),
            version: 2,
        },
        0,
        0,
    );
    send_call_ok(
        &mut core,
        app1,
        ObjectId::SESSION,
        Request::CreateDialog {
            queued_before: 2,
            new_id: oid(6),
            version: 2,
            surface: oid(5),
            parent: oid(3).get(),
            modal: false,
        },
        0,
        0,
    );

    let v1_shell_evts = drain_decoded_events(&mut core, shell);
    assert!(
        !v1_shell_evts.iter().any(|(_, e)| matches!(
            e,
            Event::Shell(
                ShellEvent::ViewReady { .. }
                    | ShellEvent::ViewUnresponsive { .. }
                    | ShellEvent::ViewRecovered { .. }
                    | ShellEvent::AppDialogRequested { .. }
            )
        )),
        "v1 ShellManager must never receive v2-only reports: {v1_shell_evts:?}"
    );
    // Non-shell app2 receives zero ShellEvents.
    let app2_evts = drain_decoded_events(&mut core, app2);
    assert!(!app2_evts.iter().any(|(_, e)| matches!(e, Event::Shell(_))));

    // Part B: ViewReady is emitted at most once per view (second commit emits 0 duplicates).
    let (mut core2, a1, _a2, sh2) = v2_server_with_reserved(0);
    send_call_ok(
        &mut core2,
        sh2,
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: InterfaceId::ShellManager.number(),
            version: 2,
            new_id: oid(2),
        },
        0,
        0,
    );
    send_call_ok(
        &mut core2,
        a1,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(2),
            version: 2,
        },
        0,
        0,
    );
    send_call_ok(
        &mut core2,
        a1,
        ObjectId::SESSION,
        Request::CreateAppView {
            queued_before: 0,
            new_id: oid(3),
            version: 2,
            surface: oid(2),
        },
        0,
        0,
    );
    send_call_ok(
        &mut core2,
        a1,
        ObjectId::SESSION,
        Request::CreateBuffer {
            queued_before: 0,
            new_id: oid(4),
            version: 1,
            width: 8,
            height: 8,
            stride: 32,
            format: PixelFormat::Rgba8Premul,
        },
        1,
        256,
    );
    let _ = drain_decoded_events(&mut core2, sh2);
    send_queued(
        &mut core2,
        a1,
        oid(2),
        Request::SurfaceCommitV2 {
            seq: 1,
            buffer: oid(4),
            damage: DamageRectList::new(),
            trace: 0,
        },
    );
    assert!(core2.latch_and_complete(a1, oid(2)));
    let _ = drain_decoded_events(&mut core2, a1);
    let first_evts = drain_decoded_events(&mut core2, sh2);
    assert_eq!(
        first_evts
            .iter()
            .filter(|(_, e)| matches!(e, Event::Shell(ShellEvent::ViewReady { view_id: 1, .. })))
            .count(),
        1
    );
    send_queued(
        &mut core2,
        a1,
        oid(2),
        Request::SurfaceCommitV2 {
            seq: 2,
            buffer: oid(4),
            damage: DamageRectList::new(),
            trace: 0,
        },
    );
    assert!(core2.latch_and_complete(a1, oid(2)));
    let second_evts = drain_decoded_events(&mut core2, sh2);
    assert_eq!(
        second_evts
            .iter()
            .filter(|(_, e)| matches!(e, Event::Shell(ShellEvent::ViewReady { .. })))
            .count(),
        0
    );
}

#[test]
fn app_session_rejected_for_all_12_shell_requests() {
    let all_12: [(&str, ShellRequest); 12] = [
        (
            "CreateShellSurface",
            ShellRequest::CreateShellSurface {
                queued_before: 0,
                new_id: oid(10),
                version: 2,
                surface: oid(2),
                role: ShellSurfaceRole::Overlay,
            },
        ),
        (
            "ActivateView",
            ShellRequest::ActivateView {
                queued_before: 0,
                view_id: 1,
            },
        ),
        (
            "RequestStop",
            ShellRequest::RequestStop {
                queued_before: 0,
                session_id: 0,
                scope: ShellStopScope::FocusedJobs,
            },
        ),
        ("DestroyManager", ShellRequest::DestroyManager),
        (
            "FocusView",
            ShellRequest::FocusView {
                queued_before: 0,
                view_id: 1,
            },
        ),
        (
            "AddLogicalOutput",
            ShellRequest::AddLogicalOutput {
                queued_before: 0,
                x: 800,
                y: 0,
                width: 800,
                height: 480,
                transform: OutputTransform::Normal,
                scale_num: 1,
                scale_den: 1,
            },
        ),
        (
            "RemoveLogicalOutput",
            ShellRequest::RemoveLogicalOutput {
                queued_before: 0,
                output_id: 1,
            },
        ),
        (
            "SetPlacement",
            ShellRequest::SetPlacement {
                queued_before: 0,
                layer: ShellLayer::Shell,
                x: 0,
                y: 0,
                width: 800,
                height: 24,
            },
        ),
        (
            "SetPlacementV2",
            ShellRequest::SetPlacementV2 {
                queued_before: 0,
                layer: ShellLayer::Overlay,
                x: 0,
                y: 24,
                width: 800,
                height: 40,
                output_id: 0,
            },
        ),
        ("DestroySurface", ShellRequest::DestroySurface),
        (
            "SetVisible",
            ShellRequest::SetVisible {
                queued_before: 0,
                visible: false,
            },
        ),
        (
            "SetLayer",
            ShellRequest::SetLayer {
                queued_before: 0,
                layer: ShellLayer::Overlay,
            },
        ),
    ];

    for (label, shell_req) in all_12 {
        // Exercise three distinct forged target classes per shell request:
        // (a) app's own live Buffer (oid(4), colliding with shell's ShellSurface ID) -> decode violation + close,
        // (b) app's own live AppView (oid(3), colliding with shell's ShellManager ID) -> decode violation + close,
        // (c) shell's live ShellSurface ID not in app's table (oid(22)) -> UnknownObject + close.
        for target_kind in [
            "own_buffer_same_id",
            "own_app_view_same_id",
            "shell_handle_cross_session",
        ] {
            let (mut core, app1, _app2, shell) = v2_server_with_reserved(24);
            // Privileged shell binds ShellManager at oid(3) and ShellSurface at oid(4)
            // (same numeric IDs as app1's AppView and Buffer), plus a second pair at oid(21)/oid(22).
            send_call_ok(
                &mut core,
                shell,
                ObjectId::SESSION,
                Request::CreateSurface {
                    queued_before: 0,
                    new_id: oid(2),
                    version: 2,
                },
                0,
                0,
            );
            send_call_ok(
                &mut core,
                shell,
                ObjectId::SESSION,
                Request::Bind {
                    queued_before: 0,
                    interface: InterfaceId::ShellManager.number(),
                    version: 2,
                    new_id: oid(3),
                },
                0,
                0,
            );
            send_call_ok(
                &mut core,
                shell,
                oid(3),
                Request::Shell(ShellRequest::CreateShellSurface {
                    queued_before: 0,
                    new_id: oid(4),
                    version: 2,
                    surface: oid(2),
                    role: ShellSurfaceRole::Overlay,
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
                    new_id: oid(21),
                    version: 2,
                },
                0,
                0,
            );
            send_call_ok(
                &mut core,
                shell,
                oid(3),
                Request::Shell(ShellRequest::CreateShellSurface {
                    queued_before: 0,
                    new_id: oid(22),
                    version: 2,
                    surface: oid(21),
                    role: ShellSurfaceRole::StatusBar,
                }),
                0,
                0,
            );

            // App session fails Bind(0x0100) v1/v2 AND Bind(0x0101) v1/v2 with PermissionDenied while staying alive.
            for iface in [
                InterfaceId::ShellManager.number(),
                InterfaceId::ShellSurface.number(),
            ] {
                for ver in [1_u32, 2_u32] {
                    send_call_err(
                        &mut core,
                        app1,
                        ObjectId::SESSION,
                        Request::Bind {
                            queued_before: 0,
                            interface: iface,
                            version: ver,
                            new_id: oid(2),
                        },
                        0,
                        0,
                        CallError::PermissionDenied,
                        u32::from(iface),
                    );
                }
            }
            // Give app1 live objects at oid(2) (Surface), oid(3) (AppView), and oid(4) (Buffer)
            // colliding numerically with shell's live ShellManager / ShellSurface IDs.
            send_call_ok(
                &mut core,
                app1,
                ObjectId::SESSION,
                Request::CreateSurface {
                    queued_before: 0,
                    new_id: oid(2),
                    version: 2,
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
                    version: 2,
                    surface: oid(2),
                },
                0,
                0,
            );
            send_call_ok(
                &mut core,
                app1,
                ObjectId::SESSION,
                Request::CreateBuffer {
                    queued_before: 0,
                    new_id: oid(4),
                    version: 1,
                    width: 8,
                    height: 8,
                    stride: 32,
                    format: PixelFormat::Rgba8Premul,
                },
                1,
                256,
            );

            let views_before = core.scene().view_count();
            let outputs_before = core.scene().output_count();
            let shell_overlay_vis_before = core.scene().is_visible(kosmo_scene::ViewKey::new(1));
            let shell_bar_vis_before = core.scene().is_visible(kosmo_scene::ViewKey::new(2));

            let target_oid = match target_kind {
                "own_buffer_same_id" => oid(4),
                "own_app_view_same_id" => oid(3),
                "shell_handle_cross_session" => oid(22),
                _ => unreachable!(),
            };
            let forged = encode_req(target_oid, Request::Shell(shell_req));
            let step = core.send_request(app1, &forged, 0, 0);
            assert!(
                step.closed,
                "{label} ({target_kind}): forged shell request must close app session"
            );
            assert!(step.reply.is_none());
            let mut saw_violation = None;
            while let Some(evt_bytes) = core.pop_event(app1) {
                if let Ok((_, Message::Event(Event::Violation { reason, .. }))) =
                    decode_with_interface(&evt_bytes, InterfaceId::Session, 2, Direction::Event)
                {
                    saw_violation = Some(reason);
                }
            }
            let reason = saw_violation.expect("expected Violation event on forged shell request");
            if target_kind == "shell_handle_cross_session" {
                assert_eq!(reason, ViolationReason::UnknownObject, "{label}");
            } else {
                assert_ne!(
                    reason,
                    ViolationReason::UnknownObject,
                    "{label} ({target_kind}): must decode against live app object, not UnknownObject"
                );
            }
            // App's own view was torn down on close, while both shell views and shell session remain intact.
            assert_eq!(
                core.scene().view_count(),
                views_before - 1,
                "{label} ({target_kind}): shell views untouched"
            );
            assert_eq!(
                core.scene().output_count(),
                outputs_before,
                "{label} ({target_kind}): outputs untouched"
            );
            assert_eq!(
                core.scene().is_visible(kosmo_scene::ViewKey::new(1)),
                shell_overlay_vis_before
            );
            assert_eq!(
                core.scene().is_visible(kosmo_scene::ViewKey::new(2)),
                shell_bar_vis_before
            );
            assert!(
                !core.session_is_closed(shell),
                "{label} ({target_kind}): shell session stays alive"
            );
            assert!(
                core.drain_pending_stop_requests().is_empty(),
                "{label} ({target_kind}): no stop queued"
            );
            assert_eq!(
                core.active_shell_session(),
                Some(shell),
                "{label} ({target_kind}): shell slot intact"
            );
        }
    }
}

#[test]
fn desktop_protocol_contract_negatives_suite() {
    // Hello major version mismatch -> VersionMismatch + immediate close.
    {
        let cfg = ServerConfig::v0_v2(Epoch::new(1));
        let pt = PolicyTable::new(cfg.quotas).with_peer(PeerId(1), SessionRole::APPLICATION, None);
        let mut core = ServerCore::new(cfg, 4, &[], pt, NoopPolicy).unwrap();
        let s = core.open_session(PeerId(1)).unwrap();
        let bad_hello = encode_req(
            ObjectId::SESSION,
            Request::Hello {
                queued_before: 0,
                major: PROTOCOL_MAJOR.wrapping_add(1),
                session_version: 2,
            },
        );
        let step = core.send_request(s, &bad_hello, 0, 0);
        assert!(step.closed);
        assert_eq!(
            decode_session_evt(&step.reply.expect("VersionMismatch reply")),
            Event::Reply {
                status: ReplyStatus::Error(CallError::VersionMismatch),
                detail: u32::from(PROTOCOL_MAJOR),
            }
        );
    }

    // v1-negotiated session sending v2-only requests -> protocol violation + close
    // (UnknownOperation for v2 opcodes; TooLong for 40-byte SetPlacementV2 on v1 ShellSurface).
    for case in [
        "CreatePopup",
        "CreateDialog",
        "FocusView",
        "SetVisible",
        "SetLayer",
        "SetPlacementV2",
    ] {
        let cfg = ServerConfig::v0_v2(Epoch::new(1));
        let role = if matches!(case, "CreatePopup" | "CreateDialog") {
            SessionRole::APPLICATION
        } else {
            SessionRole::SHELL
        };
        let pt = PolicyTable::new(cfg.quotas).with_peer(PeerId(1), role, None);
        let mut core = ServerCore::new(cfg, 4, &[], pt, NoopPolicy).unwrap();
        let s = core.open_session(PeerId(1)).unwrap();
        let _ = establish_version(&mut core, s, 1);
        send_call_ok(
            &mut core,
            s,
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 0,
                new_id: oid(2),
                version: 1,
            },
            0,
            0,
        );
        let frame = match case {
            "CreatePopup" => {
                send_call_ok(
                    &mut core,
                    s,
                    ObjectId::SESSION,
                    Request::CreateSurface {
                        queued_before: 0,
                        new_id: oid(3),
                        version: 1,
                    },
                    0,
                    0,
                );
                encode_req(
                    ObjectId::SESSION,
                    Request::CreatePopup {
                        queued_before: 0,
                        new_id: oid(4),
                        version: 1,
                        surface: oid(3),
                        parent: oid(2),
                        anchor_x: 0,
                        anchor_y: 0,
                        anchor_width: 10,
                        anchor_height: 10,
                        width: 40,
                        height: 20,
                    },
                )
            }
            "CreateDialog" => encode_req(
                ObjectId::SESSION,
                Request::CreateDialog {
                    queued_before: 0,
                    new_id: oid(3),
                    version: 2,
                    surface: oid(2),
                    parent: 0,
                    modal: true,
                },
            ),
            "FocusView" => {
                send_call_ok(
                    &mut core,
                    s,
                    ObjectId::SESSION,
                    Request::Bind {
                        queued_before: 0,
                        interface: InterfaceId::ShellManager.number(),
                        version: 1,
                        new_id: oid(3),
                    },
                    0,
                    0,
                );
                encode_req(
                    oid(3),
                    Request::Shell(ShellRequest::FocusView {
                        queued_before: 0,
                        view_id: 1,
                    }),
                )
            }
            "SetVisible" | "SetLayer" | "SetPlacementV2" => {
                send_call_ok(
                    &mut core,
                    s,
                    ObjectId::SESSION,
                    Request::Bind {
                        queued_before: 0,
                        interface: InterfaceId::ShellManager.number(),
                        version: 1,
                        new_id: oid(3),
                    },
                    0,
                    0,
                );
                send_call_ok(
                    &mut core,
                    s,
                    oid(3),
                    Request::Shell(ShellRequest::CreateShellSurface {
                        queued_before: 0,
                        new_id: oid(4),
                        version: 1,
                        surface: oid(2),
                        role: ShellSurfaceRole::StatusBar,
                    }),
                    0,
                    0,
                );
                if case == "SetVisible" {
                    encode_req(
                        oid(4),
                        Request::Shell(ShellRequest::SetVisible {
                            queued_before: 0,
                            visible: false,
                        }),
                    )
                } else if case == "SetLayer" {
                    encode_req(
                        oid(4),
                        Request::Shell(ShellRequest::SetLayer {
                            queued_before: 0,
                            layer: ShellLayer::Overlay,
                        }),
                    )
                } else {
                    encode_req(
                        oid(4),
                        Request::Shell(ShellRequest::SetPlacementV2 {
                            queued_before: 0,
                            layer: ShellLayer::Overlay,
                            x: 0,
                            y: 24,
                            width: 800,
                            height: 40,
                            output_id: 0,
                        }),
                    )
                }
            }
            _ => unreachable!(),
        };
        let expected_reason = if case == "SetPlacementV2" {
            ViolationReason::TooLong
        } else {
            ViolationReason::UnknownOperation
        };
        send_expect_violation(&mut core, s, &frame, expected_reason, case);
    }

    // UnknownObject (including cross-session parent ID) and WrongKind object arguments.
    {
        let (mut core, app1, app2, _shell) = v2_server_with_reserved(0);
        send_call_ok(
            &mut core,
            app2,
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 0,
                new_id: oid(50),
                version: 2,
            },
            0,
            0,
        );
        send_call_ok(
            &mut core,
            app1,
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 0,
                new_id: oid(2),
                version: 2,
            },
            0,
            0,
        );
        let cross_sess_popup = encode_req(
            ObjectId::SESSION,
            Request::CreatePopup {
                queued_before: 0,
                new_id: oid(3),
                version: 1,
                surface: oid(2),
                parent: oid(50),
                anchor_x: 0,
                anchor_y: 0,
                anchor_width: 10,
                anchor_height: 10,
                width: 40,
                height: 20,
            },
        );
        send_expect_violation(
            &mut core,
            app1,
            &cross_sess_popup,
            ViolationReason::UnknownObject,
            "cross-session CreatePopup parent",
        );

        // WrongKind(69): passing a Buffer where CreateAppView expects a Surface.
        send_call_ok(
            &mut core,
            app2,
            ObjectId::SESSION,
            Request::CreateBuffer {
                queued_before: 0,
                new_id: oid(51),
                version: 1,
                width: 8,
                height: 8,
                stride: 32,
                format: PixelFormat::Rgba8Premul,
            },
            1,
            256,
        );
        let wrong_kind = encode_req(
            ObjectId::SESSION,
            Request::CreateAppView {
                queued_before: 0,
                new_id: oid(52),
                version: 2,
                surface: oid(51),
            },
        );
        send_expect_violation(
            &mut core,
            app2,
            &wrong_kind,
            ViolationReason::WrongKind,
            "CreateAppView with Buffer as surface",
        );

        // Also check CreatePopup parent argument WrongKind(69).
        let (mut core_wk, app_wk, _a2_wk, _sh_wk) = v2_server_with_reserved(0);
        send_call_ok(
            &mut core_wk,
            app_wk,
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 0,
                new_id: oid(2),
                version: 2,
            },
            0,
            0,
        );
        send_call_ok(
            &mut core_wk,
            app_wk,
            ObjectId::SESSION,
            Request::CreateBuffer {
                queued_before: 0,
                new_id: oid(3),
                version: 1,
                width: 8,
                height: 8,
                stride: 32,
                format: PixelFormat::Rgba8Premul,
            },
            1,
            256,
        );
        let wrong_popup_parent = encode_req(
            ObjectId::SESSION,
            Request::CreatePopup {
                queued_before: 0,
                new_id: oid(4),
                version: 1,
                surface: oid(2),
                parent: oid(3),
                anchor_x: 0,
                anchor_y: 0,
                anchor_width: 10,
                anchor_height: 10,
                width: 40,
                height: 20,
            },
        );
        send_expect_violation(
            &mut core_wk,
            app_wk,
            &wrong_popup_parent,
            ViolationReason::WrongKind,
            "CreatePopup with Buffer as parent",
        );
    }

    // Oversized frame (> MAX_FRAME on v1, > MAX_FRAME_V2 on v2) -> TooLong + close.
    for (sess_ver, limit) in [(1_u32, MAX_FRAME), (2_u32, MAX_FRAME_V2)] {
        let cfg = ServerConfig::v0_v2(Epoch::new(1));
        let pt = PolicyTable::new(cfg.quotas).with_peer(PeerId(1), SessionRole::APPLICATION, None);
        let mut core = ServerCore::new(cfg, 4, &[], pt, NoopPolicy).unwrap();
        let s = core.open_session(PeerId(1)).unwrap();
        let _ = establish_version(&mut core, s, sess_ver);
        let oversized_len = limit + 4;
        let mut frame = vec![0_u8; oversized_len];
        frame[0..4].copy_from_slice(&ObjectId::SESSION.get().to_le_bytes());
        frame[4..6].copy_from_slice(&5_u16.to_le_bytes());
        frame[6..8].copy_from_slice(&u16::try_from(oversized_len).unwrap().to_le_bytes());
        send_expect_violation(
            &mut core,
            s,
            &frame,
            ViolationReason::TooLong,
            "oversized frame",
        );
    }

    // Surface role conflict: second role attachment on active OR RoleLost surface -> StateViolation.
    {
        let (mut core, app1, _app2, _shell) = v2_server_with_reserved(0);
        send_call_ok(
            &mut core,
            app1,
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 0,
                new_id: oid(2),
                version: 2,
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
                version: 2,
                surface: oid(2),
            },
            0,
            0,
        );
        let dup_role = encode_req(
            ObjectId::SESSION,
            Request::CreateDialog {
                queued_before: 0,
                new_id: oid(4),
                version: 2,
                surface: oid(2),
                parent: 0,
                modal: false,
            },
        );
        send_expect_violation(
            &mut core,
            app1,
            &dup_role,
            ViolationReason::StateViolation,
            "CreateDialog on already-roled Surface",
        );

        // Destroy AppView so Surface enters RoleLost, then attempt a second role attachment.
        let (mut core_rl, app_rl, _a2_rl, _sh_rl) = v2_server_with_reserved(0);
        send_call_ok(
            &mut core_rl,
            app_rl,
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 0,
                new_id: oid(2),
                version: 2,
            },
            0,
            0,
        );
        send_call_ok(
            &mut core_rl,
            app_rl,
            ObjectId::SESSION,
            Request::CreateAppView {
                queued_before: 0,
                new_id: oid(3),
                version: 2,
                surface: oid(2),
            },
            0,
            0,
        );
        send_queued(&mut core_rl, app_rl, oid(3), Request::AppViewDestroy);
        let rebind_after_loss = encode_req(
            ObjectId::SESSION,
            Request::CreateDialog {
                queued_before: 1,
                new_id: oid(4),
                version: 2,
                surface: oid(2),
                parent: 0,
                modal: false,
            },
        );
        send_expect_violation(
            &mut core_rl,
            app_rl,
            &rebind_after_loss,
            ViolationReason::StateViolation,
            "CreateDialog on RoleLost Surface",
        );
    }

    // Restricted and Application sessions calling Bind(0x0100) v1/v2 -> PermissionDenied, stay alive.
    {
        let cfg = ServerConfig::v0_v2(Epoch::new(1));
        let pt = PolicyTable::new(cfg.quotas).with_peer(PeerId(1), SessionRole::APPLICATION, None);
        let mut core = ServerCore::new(cfg, 4, &[], pt, NoopPolicy).unwrap();
        for peer in [PeerId(1), PeerId(999)] {
            let s = core.open_session(peer).unwrap();
            let _ = establish_version(&mut core, s, 2);
            send_call_err(
                &mut core,
                s,
                ObjectId::SESSION,
                Request::Bind {
                    queued_before: 0,
                    interface: InterfaceId::ShellManager.number(),
                    version: 2,
                    new_id: oid(2),
                },
                0,
                0,
                CallError::PermissionDenied,
                u32::from(InterfaceId::ShellManager.number()),
            );
            assert!(!core.session_is_closed(s));
        }
    }

    // Forbidden layer, reserved strip overlap, invalid output_id, and out-of-bounds placement.
    {
        let (mut core, _app1, _app2, shell) = v2_server_with_reserved(24);
        send_call_ok(
            &mut core,
            shell,
            ObjectId::SESSION,
            Request::Bind {
                queued_before: 0,
                interface: InterfaceId::ShellManager.number(),
                version: 2,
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
                version: 2,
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
                version: 2,
                surface: oid(3),
                role: ShellSurfaceRole::Overlay,
            }),
            0,
            0,
        );
        let before_rect = core.view_output_rect(1);
        send_call_err(
            &mut core,
            shell,
            oid(4),
            Request::Shell(ShellRequest::SetPlacementV2 {
                queued_before: 0,
                layer: ShellLayer::Trusted,
                x: 0,
                y: 24,
                width: 100,
                height: 40,
                output_id: 0,
            }),
            0,
            0,
            CallError::PermissionDenied,
            u32::from(InterfaceId::ShellSurface.number()),
        );
        send_call_err(
            &mut core,
            shell,
            oid(4),
            Request::Shell(ShellRequest::SetPlacementV2 {
                queued_before: 0,
                layer: ShellLayer::Overlay,
                x: 0,
                y: 8,
                width: 100,
                height: 40,
                output_id: 0,
            }),
            0,
            0,
            CallError::InvalidArgument,
            0,
        );
        send_call_err(
            &mut core,
            shell,
            oid(4),
            Request::Shell(ShellRequest::SetPlacementV2 {
                queued_before: 0,
                layer: ShellLayer::Overlay,
                x: 0,
                y: 24,
                width: 100,
                height: 40,
                output_id: 5,
            }),
            0,
            0,
            CallError::InvalidArgument,
            0,
        );
        send_call_err(
            &mut core,
            shell,
            oid(4),
            Request::Shell(ShellRequest::SetPlacementV2 {
                queued_before: 0,
                layer: ShellLayer::Overlay,
                x: 750,
                y: 24,
                width: 100,
                height: 40,
                output_id: 0,
            }),
            0,
            0,
            CallError::InvalidArgument,
            0,
        );
        assert_eq!(core.view_output_rect(1), before_rect);
    }

    // Invalid Popup/Dialog cases (zero leaks) and stale/zero AckConfigure silence.
    {
        let mut cfg = ServerConfig::v0_v2(Epoch::new(1));
        cfg.output_width = 800;
        cfg.output_height = 480;
        cfg.quotas.max_surfaces = 16;
        cfg.quotas.max_views = 12;
        let dual_role = SessionRole {
            application: true,
            shell: true,
        };
        let pt = PolicyTable::new(cfg.quotas).with_peer(PeerId(1), dual_role, None);
        let mut core = ServerCore::new(cfg, 4, &[], pt, FullscreenPolicy::new(800, 480)).unwrap();
        let s = core.open_session(PeerId(1)).unwrap();
        let _ = establish_version(&mut core, s, 2);

        // Unplaced surface (no view role) as popup parent -> InvalidArgument, 0 leaked views/copies.
        send_call_ok(
            &mut core,
            s,
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 0,
                new_id: oid(2),
                version: 2,
            },
            0,
            0,
        );
        send_call_ok(
            &mut core,
            s,
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 0,
                new_id: oid(3),
                version: 2,
            },
            0,
            0,
        );
        let views_0 = core.scene().view_count();
        let bytes_0 = core.private_copy_bytes();
        send_call_err(
            &mut core,
            s,
            ObjectId::SESSION,
            Request::CreatePopup {
                queued_before: 0,
                new_id: oid(4),
                version: 1,
                surface: oid(3),
                parent: oid(2),
                anchor_x: 0,
                anchor_y: 0,
                anchor_width: 10,
                anchor_height: 10,
                width: 40,
                height: 20,
            },
            0,
            0,
            CallError::InvalidArgument,
            0,
        );
        assert_eq!(core.scene().view_count(), views_0);
        assert_eq!(core.private_copy_bytes(), bytes_0);

        // Attach AppView v2 to oid(2) -> now placed 800x480; also tests AppView.AckConfigure.
        send_call_ok(
            &mut core,
            s,
            ObjectId::SESSION,
            Request::CreateAppView {
                queued_before: 0,
                new_id: oid(4),
                version: 2,
                surface: oid(2),
            },
            0,
            0,
        );
        let app_evts = drain_decoded_events(&mut core, s);
        let issued_serial = app_evts
            .iter()
            .find_map(|(obj, e)| match (*obj, *e) {
                (o, Event::AppViewConfigureV2 { serial, .. }) if o == oid(4) => Some(serial),
                _ => None,
            })
            .expect("AppView v2 Configure serial");
        assert_eq!(core.last_acked_configure_serial(s, oid(4)), None);
        assert_eq!(core.pending_configure_serial_count(s, oid(4)), 1);

        // serial == 0 and unissued serial 999 are silently ignored without closing session.
        send_queued(
            &mut core,
            s,
            oid(4),
            Request::AppViewAckConfigure { serial: 0 },
        );
        send_queued(
            &mut core,
            s,
            oid(4),
            Request::AppViewAckConfigure { serial: 999 },
        );
        assert_eq!(core.last_acked_configure_serial(s, oid(4)), None);
        assert_eq!(core.pending_configure_serial_count(s, oid(4)), 1);

        // Valid serial advances acked_serial and drains pending; replaying stale serial is ignored.
        send_queued(
            &mut core,
            s,
            oid(4),
            Request::AppViewAckConfigure {
                serial: issued_serial,
            },
        );
        assert_eq!(
            core.last_acked_configure_serial(s, oid(4)),
            Some(issued_serial)
        );
        assert_eq!(core.pending_configure_serial_count(s, oid(4)), 0);
        send_queued(
            &mut core,
            s,
            oid(4),
            Request::AppViewAckConfigure {
                serial: issued_serial,
            },
        );
        assert_eq!(
            core.last_acked_configure_serial(s, oid(4)),
            Some(issued_serial)
        );
        let qb = 4_u64;

        // Zero anchor, zero popup width/height, and out-of-parent anchor -> InvalidArgument, 0 leaks.
        let views_1 = core.scene().view_count();
        let bytes_1 = core.private_copy_bytes();
        for (ax, ay, aw, ah, pw, ph) in [
            (0_u32, 0_u32, 0_u32, 10_u32, 40_u32, 20_u32),
            (0, 0, 10, 0, 40, 20),
            (0, 0, 10, 10, 0, 20),
            (0, 0, 10, 10, 40, 0),
            (790, 0, 20, 10, 40, 20),
        ] {
            send_call_err(
                &mut core,
                s,
                ObjectId::SESSION,
                Request::CreatePopup {
                    queued_before: qb,
                    new_id: oid(5),
                    version: 1,
                    surface: oid(3),
                    parent: oid(2),
                    anchor_x: ax,
                    anchor_y: ay,
                    anchor_width: aw,
                    anchor_height: ah,
                    width: pw,
                    height: ph,
                },
                0,
                0,
                CallError::InvalidArgument,
                0,
            );
        }
        assert_eq!(core.scene().view_count(), views_1);
        assert_eq!(core.private_copy_bytes(), bytes_1);

        // Nested popups up to MAX_POPUP_DEPTH (4) succeed; depth 5 fails with InvalidArgument and 0 leaks.
        let mut parent_surf = oid(2);
        let mut next_id = 5_u32;
        for depth in 1..=4_u32 {
            let pop_surf = if depth == 1 {
                oid(3)
            } else {
                let id = oid(next_id);
                next_id += 1;
                send_call_ok(
                    &mut core,
                    s,
                    ObjectId::SESSION,
                    Request::CreateSurface {
                        queued_before: qb,
                        new_id: id,
                        version: 2,
                    },
                    0,
                    0,
                );
                id
            };
            let pop_obj = oid(next_id);
            next_id += 1;
            send_call_ok(
                &mut core,
                s,
                ObjectId::SESSION,
                Request::CreatePopup {
                    queued_before: qb,
                    new_id: pop_obj,
                    version: 1,
                    surface: pop_surf,
                    parent: parent_surf,
                    anchor_x: 0,
                    anchor_y: 0,
                    anchor_width: 20,
                    anchor_height: 20,
                    width: 60,
                    height: 40,
                },
                0,
                0,
            );
            parent_surf = pop_surf;
        }
        let s_d5 = oid(next_id);
        next_id += 1;
        send_call_ok(
            &mut core,
            s,
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: qb,
                new_id: s_d5,
                version: 2,
            },
            0,
            0,
        );
        let views_d4 = core.scene().view_count();
        let bytes_d4 = core.private_copy_bytes();
        send_call_err(
            &mut core,
            s,
            ObjectId::SESSION,
            Request::CreatePopup {
                queued_before: qb,
                new_id: oid(next_id),
                version: 1,
                surface: s_d5,
                parent: parent_surf,
                anchor_x: 0,
                anchor_y: 0,
                anchor_width: 10,
                anchor_height: 10,
                width: 40,
                height: 20,
            },
            0,
            0,
            CallError::InvalidArgument,
            0,
        );
        assert_eq!(core.scene().view_count(), views_d4);
        assert_eq!(core.private_copy_bytes(), bytes_d4);

        // CreateDialog with ShellSurface Overlay parent -> InvalidArgument, 0 leaks.
        let mgr_id = oid(next_id);
        next_id += 1;
        send_call_ok(
            &mut core,
            s,
            ObjectId::SESSION,
            Request::Bind {
                queued_before: qb,
                interface: InterfaceId::ShellManager.number(),
                version: 2,
                new_id: mgr_id,
            },
            0,
            0,
        );
        let ov_surf = oid(next_id);
        next_id += 1;
        send_call_ok(
            &mut core,
            s,
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: qb,
                new_id: ov_surf,
                version: 2,
            },
            0,
            0,
        );
        let ov_obj = oid(next_id);
        next_id += 1;
        send_call_ok(
            &mut core,
            s,
            mgr_id,
            Request::Shell(ShellRequest::CreateShellSurface {
                queued_before: qb,
                new_id: ov_obj,
                version: 2,
                surface: ov_surf,
                role: ShellSurfaceRole::Overlay,
            }),
            0,
            0,
        );
        let views_ov = core.scene().view_count();
        let bytes_ov = core.private_copy_bytes();
        send_call_err(
            &mut core,
            s,
            ObjectId::SESSION,
            Request::CreateDialog {
                queued_before: qb,
                new_id: oid(next_id),
                version: 2,
                surface: s_d5,
                parent: ov_obj.get(),
                modal: true,
            },
            0,
            0,
            CallError::InvalidArgument,
            0,
        );
        assert_eq!(core.scene().view_count(), views_ov);
        assert_eq!(core.private_copy_bytes(), bytes_ov);

        // ServerCore itself rejects ShellSurface parents under NoopPolicy (independent of WindowPolicy).
        {
            let cfg_np = ServerConfig::v0_v2(Epoch::new(1));
            let dual = SessionRole {
                application: true,
                shell: true,
            };
            let pt_np = PolicyTable::new(cfg_np.quotas).with_peer(PeerId(1), dual, None);
            let mut core_np = ServerCore::new(cfg_np, 4, &[], pt_np, NoopPolicy).unwrap();
            let s_np = core_np.open_session(PeerId(1)).unwrap();
            let _ = establish_version(&mut core_np, s_np, 2);
            send_call_ok(
                &mut core_np,
                s_np,
                ObjectId::SESSION,
                Request::Bind {
                    queued_before: 0,
                    interface: InterfaceId::ShellManager.number(),
                    version: 2,
                    new_id: oid(2),
                },
                0,
                0,
            );
            send_call_ok(
                &mut core_np,
                s_np,
                ObjectId::SESSION,
                Request::CreateSurface {
                    queued_before: 0,
                    new_id: oid(3),
                    version: 2,
                },
                0,
                0,
            );
            send_call_ok(
                &mut core_np,
                s_np,
                oid(2),
                Request::Shell(ShellRequest::CreateShellSurface {
                    queued_before: 0,
                    new_id: oid(4),
                    version: 2,
                    surface: oid(3),
                    role: ShellSurfaceRole::Overlay,
                }),
                0,
                0,
            );
            send_call_ok(
                &mut core_np,
                s_np,
                ObjectId::SESSION,
                Request::CreateSurface {
                    queued_before: 0,
                    new_id: oid(5),
                    version: 2,
                },
                0,
                0,
            );
            let np_views = core_np.scene().view_count();
            send_call_err(
                &mut core_np,
                s_np,
                ObjectId::SESSION,
                Request::CreateDialog {
                    queued_before: 0,
                    new_id: oid(6),
                    version: 2,
                    surface: oid(5),
                    parent: oid(4).get(),
                    modal: true,
                },
                0,
                0,
                CallError::InvalidArgument,
                0,
            );
            assert_eq!(core_np.scene().view_count(), np_views);
        }

        // Modal dialogs up to MAX_MODAL_DEPTH (2) succeed; 3rd modal returns QuotaExceeded with 0 leaks.
        let dlg1_obj = oid(next_id);
        next_id += 1;
        send_call_ok(
            &mut core,
            s,
            ObjectId::SESSION,
            Request::CreateDialog {
                queued_before: qb,
                new_id: dlg1_obj,
                version: 2,
                surface: s_d5,
                parent: oid(4).get(),
                modal: true,
            },
            0,
            0,
        );
        let s_m2 = oid(next_id);
        next_id += 1;
        send_call_ok(
            &mut core,
            s,
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: qb,
                new_id: s_m2,
                version: 2,
            },
            0,
            0,
        );
        let dlg2_obj = oid(next_id);
        next_id += 1;
        send_call_ok(
            &mut core,
            s,
            ObjectId::SESSION,
            Request::CreateDialog {
                queued_before: qb,
                new_id: dlg2_obj,
                version: 2,
                surface: s_m2,
                parent: dlg1_obj.get(),
                modal: true,
            },
            0,
            0,
        );
        let s_m3 = oid(next_id);
        next_id += 1;
        send_call_ok(
            &mut core,
            s,
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: qb,
                new_id: s_m3,
                version: 2,
            },
            0,
            0,
        );
        let views_m2 = core.scene().view_count();
        let bytes_m2 = core.private_copy_bytes();
        send_call_err(
            &mut core,
            s,
            ObjectId::SESSION,
            Request::CreateDialog {
                queued_before: qb,
                new_id: oid(next_id),
                version: 2,
                surface: s_m3,
                parent: dlg2_obj.get(),
                modal: true,
            },
            0,
            0,
            CallError::QuotaExceeded,
            kosmo_proto::QuotaKind::Views.code(),
        );
        assert_eq!(core.scene().view_count(), views_m2);
        assert_eq!(core.private_copy_bytes(), bytes_m2);
    }
}

#[test]
fn shell_role_unique_for_session_lifetime() {
    let cfg = ServerConfig::v0_v2(Epoch::new(1));
    let p_app = PeerId(1);
    let p_shell1 = PeerId(2);
    let p_shell2 = PeerId(3);
    let pt = PolicyTable::new(cfg.quotas)
        .with_peer(p_app, SessionRole::APPLICATION, None)
        .with_peer(p_shell1, SessionRole::SHELL, None)
        .with_peer(p_shell2, SessionRole::SHELL, None);
    let mut core = ServerCore::new(cfg, 8, &[], pt, NoopPolicy).unwrap();

    let app = core.open_session(p_app).unwrap();
    let shell1 = core.open_session(p_shell1).unwrap();
    let shell2 = core.open_session(p_shell2).unwrap();
    assert_eq!(core.active_shell_session(), Some(shell1));

    let w_app = establish_version(&mut core, app, 2);
    let w_s1 = establish_version(&mut core, shell1, 2);
    let w_s2 = establish_version(&mut core, shell2, 2);

    if let Event::Welcome { interfaces, .. } = w_s1 {
        assert_eq!(interfaces.version_of(InterfaceId::ShellManager), Some(2));
    } else {
        panic!("expected Welcome for shell1");
    }
    for (label, w) in [("app", w_app), ("shell2", w_s2)] {
        if let Event::Welcome { interfaces, .. } = w {
            assert_eq!(
                interfaces.version_of(InterfaceId::ShellManager),
                None,
                "{label} must not be offered ShellManager"
            );
        } else {
            panic!("expected Welcome for {label}");
        }
    }

    // Mutate PolicyTable mid-session: elevate p_app to SHELL and downgrade p_shell1 to RESTRICTED.
    // Neither change may elevate existing non-shell sessions nor revoke existing shell1's pinned role.
    core.update_peer_policy(p_app, SessionRole::SHELL, None);
    core.update_peer_policy(p_shell1, SessionRole::RESTRICTED, None);
    assert!(core.session(shell1).unwrap().role().shell);
    assert!(!core.session(app).unwrap().role().shell);
    assert!(!core.session(shell2).unwrap().role().shell);

    send_call_ok(
        &mut core,
        shell1,
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: InterfaceId::ShellManager.number(),
            version: 2,
            new_id: oid(2),
        },
        0,
        0,
    );
    for denied_sess in [app, shell2] {
        send_call_err(
            &mut core,
            denied_sess,
            ObjectId::SESSION,
            Request::Bind {
                queued_before: 0,
                interface: InterfaceId::ShellManager.number(),
                version: 2,
                new_id: oid(2),
            },
            0,
            0,
            CallError::PermissionDenied,
            u32::from(InterfaceId::ShellManager.number()),
        );
    }

    // Closing shell1 frees the singleton slot ONLY for newly opened sessions;
    // already-open shell2 and app remain permanently non-shell for their lifetime.
    core.close_session(shell1);
    assert_eq!(core.active_shell_session(), None);
    for still_denied in [app, shell2] {
        assert!(!core.session(still_denied).unwrap().role().shell);
        send_call_err(
            &mut core,
            still_denied,
            ObjectId::SESSION,
            Request::Bind {
                queued_before: 0,
                interface: InterfaceId::ShellManager.number(),
                version: 2,
                new_id: oid(2),
            },
            0,
            0,
            CallError::PermissionDenied,
            u32::from(InterfaceId::ShellManager.number()),
        );
    }

    // A brand-new session for p_shell2 acquires the now-free singleton shell slot.
    let shell3 = core.open_session(p_shell2).unwrap();
    assert_eq!(core.active_shell_session(), Some(shell3));
    let _ = establish_version(&mut core, shell3, 2);
    send_call_ok(
        &mut core,
        shell3,
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: InterfaceId::ShellManager.number(),
            version: 2,
            new_id: oid(2),
        },
        0,
        0,
    );
}

#[test]
fn app_dialog_forwarded_with_authenticated_session_id() {
    // Stagger PeerIds (101..=103) well away from ServerSessionIds (1..=3) so tests
    // strictly distinguish authenticated ServerSessionId from PeerId.
    let mut cfg = ServerConfig::v0_v2(Epoch::new(1));
    cfg.output_width = 800;
    cfg.output_height = 480;
    let pt = PolicyTable::new(cfg.quotas)
        .with_peer(PeerId(101), SessionRole::APPLICATION, None)
        .with_peer(PeerId(102), SessionRole::APPLICATION, None)
        .with_peer(PeerId(103), SessionRole::SHELL, None);
    let mut core = ServerCore::new(cfg, 8, &[], pt, FullscreenPolicy::new(800, 480)).unwrap();
    let app1 = core.open_session(PeerId(101)).unwrap();
    let app2 = core.open_session(PeerId(102)).unwrap();
    let shell = core.open_session(PeerId(103)).unwrap();
    assert_ne!(app2.0, 102);
    let _ = establish_version(&mut core, app1, 2);
    let _ = establish_version(&mut core, app2, 2);
    let _ = establish_version(&mut core, shell, 2);
    send_call_ok(
        &mut core,
        shell,
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: InterfaceId::ShellManager.number(),
            version: 2,
            new_id: oid(2),
        },
        0,
        0,
    );

    // Self-stop on shell returns PermissionDenied(0x0100) without closing session.
    send_call_err(
        &mut core,
        shell,
        oid(2),
        Request::Shell(ShellRequest::RequestStop {
            queued_before: 0,
            session_id: shell.0,
            scope: ShellStopScope::FocusedJobs,
        }),
        0,
        0,
        CallError::PermissionDenied,
        u32::from(InterfaceId::ShellManager.number()),
    );
    assert!(!core.session_is_closed(shell));

    // App1 creates parent view (view 1), App2 creates parent view (view 2) + modal dialog (view 3).
    send_call_ok(
        &mut core,
        app1,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(2),
            version: 2,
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
            version: 2,
            surface: oid(2),
        },
        0,
        0,
    );
    send_call_ok(
        &mut core,
        app2,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(2),
            version: 2,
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
            version: 2,
            surface: oid(2),
        },
        0,
        0,
    );
    send_call_ok(
        &mut core,
        app2,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(4),
            version: 2,
        },
        0,
        0,
    );
    let _ = drain_decoded_events(&mut core, shell);

    // App2 trying to parent a dialog on an unknown/foreign ObjectId (oid(99)) fails without forwarding.
    send_call_err(
        &mut core,
        app2,
        ObjectId::SESSION,
        Request::CreateDialog {
            queued_before: 0,
            new_id: oid(5),
            version: 2,
            surface: oid(4),
            parent: 99,
            modal: true,
        },
        0,
        0,
        CallError::InvalidArgument,
        0,
    );
    assert!(drain_decoded_events(&mut core, shell).is_empty());

    // Valid CreateDialog from app2 forwards AppDialogRequested stamped with app2's authenticated ServerSessionId.
    send_call_ok(
        &mut core,
        app2,
        ObjectId::SESSION,
        Request::CreateDialog {
            queued_before: 0,
            new_id: oid(5),
            version: 2,
            surface: oid(4),
            parent: oid(3).get(),
            modal: true,
        },
        0,
        0,
    );
    let evts = drain_decoded_events(&mut core, shell);
    assert!(evts.contains(&(
        oid(2),
        Event::Shell(ShellEvent::AppDialogRequested {
            view_id: 3,
            session_id: app2.0,
            parent_view_id: 2,
            modal: true,
        })
    )));
    assert!(!evts.iter().any(|(_, e)| matches!(
        e,
        Event::Shell(ShellEvent::AppDialogRequested { session_id, .. }) if *session_id != app2.0
    )));
}

#[test]
fn server_core_activation_wiring_and_eligibility_negatives() {
    let (mut core, app1, app2, shell) = v2_server_with_reserved(0);
    for app in [app1, app2] {
        send_call_ok(
            &mut core,
            app,
            ObjectId::SESSION,
            Request::Bind {
                queued_before: 0,
                interface: InterfaceId::Seat.number(),
                version: 1,
                new_id: oid(2),
            },
            0,
            0,
        );
        send_call_ok(
            &mut core,
            app,
            oid(2),
            Request::SeatGetKeyboard {
                queued_before: 0,
                new_id: oid(3),
                version: 2,
            },
            0,
            0,
        );
        send_call_ok(
            &mut core,
            app,
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 0,
                new_id: oid(4),
                version: 2,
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
                new_id: oid(5),
                version: 2,
                surface: oid(4),
            },
            0,
            0,
        );
    }
    send_call_ok(
        &mut core,
        shell,
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: InterfaceId::ShellManager.number(),
            version: 2,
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
            version: 2,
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
            version: 2,
            surface: oid(3),
            role: ShellSurfaceRole::Overlay,
        }),
        0,
        0,
    );

    // Focused is app2 (view 2). Unfocused app1 cannot issue a token.
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(2)));
    assert_eq!(
        core.issue_activation_token(app1, 2, MonoTime::from_nanos(1_000)),
        Err(ActivationError::RequesterNotFocused)
    );

    // 1. TargetMismatch on ServerCore consume leaves focus unchanged.
    let tok_mismatch = core
        .issue_activation_token(app2, 1, MonoTime::from_nanos(2_000))
        .expect("focused app2 issues token for view 1");
    assert_eq!(
        core.consume_activation_token(tok_mismatch, 2, MonoTime::from_nanos(2_100)),
        ActivationOutcome::HighlightOnly(ActivationError::TargetMismatch)
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(2)));

    // 2. StaleInputSerial via real key dispatch through ServerCore::send_key.
    let tok_serial = core
        .issue_activation_token(app2, 1, MonoTime::from_nanos(3_000))
        .expect("focused app2 issues token before key press");
    let serial_before = core.latest_input_serial();
    core.send_key(KeyEvent {
        usage: HidUsage::new(0x07, 0x04),
        meaning: KeyMeaning::Char('a'),
        mods: ModSet::EMPTY,
        action: KeyAction::Press,
        time: MonoTime::from_nanos(3_500),
        synthetic: false,
    });
    assert!(core.latest_input_serial() > serial_before);
    assert_eq!(
        core.consume_activation_token(tok_serial, 1, MonoTime::from_nanos(3_600)),
        ActivationOutcome::HighlightOnly(ActivationError::StaleInputSerial)
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(2)));

    // 3. Hidden shell overlay (view 3) fails eligibility WITHOUT burning the live token;
    //    restoring visibility allows the exact same token to succeed cleanly.
    send_call_ok(
        &mut core,
        shell,
        oid(4),
        Request::Shell(ShellRequest::SetVisible {
            queued_before: 0,
            visible: false,
        }),
        0,
        0,
    );
    let tok_hidden = core
        .issue_activation_token(app2, 3, MonoTime::from_nanos(4_000))
        .expect("focused app2 issues token for hidden shell overlay");
    assert_eq!(
        core.consume_activation_token(tok_hidden, 3, MonoTime::from_nanos(4_100)),
        ActivationOutcome::HighlightOnly(ActivationError::TargetMismatch)
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(2)));
    assert!(core.activation_tracker().is_live(tok_hidden));
    send_call_ok(
        &mut core,
        shell,
        oid(4),
        Request::Shell(ShellRequest::SetVisible {
            queued_before: 0,
            visible: true,
        }),
        0,
        0,
    );
    assert_eq!(
        core.consume_activation_token(tok_hidden, 3, MonoTime::from_nanos(4_200)),
        ActivationOutcome::FocusGranted {
            target_view: 3,
            target_session: shell,
        }
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(3)));
    // Hide shell overlay -> focus returns to app2 via pre_shell_focus.
    send_call_ok(
        &mut core,
        shell,
        oid(4),
        Request::Shell(ShellRequest::SetVisible {
            queued_before: 0,
            visible: false,
        }),
        0,
        0,
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(2)));

    // 4. Stale FocusGen on transfer_focus_from_shell fails cleanly without mutating pre_shell_focus.
    send_call_ok(
        &mut core,
        shell,
        oid(4),
        Request::Shell(ShellRequest::SetVisible {
            queued_before: 0,
            visible: true,
        }),
        0,
        0,
    );
    let stale_gen = FocusGen::new(core.focus_generation().get().saturating_sub(1));
    assert_eq!(
        core.transfer_focus_from_shell(3, stale_gen),
        Err(kosmo_focus::Rejection::GenerationNotCurrent)
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(2)));

    // 5. Destroying target view retires live token via on_view_destroyed -> SessionClosed.
    let tok_view_dead = core
        .issue_activation_token(app2, 1, MonoTime::from_nanos(5_000))
        .expect("token for app1 view 1");
    send_queued(&mut core, app1, oid(5), Request::AppViewDestroy);
    assert_eq!(
        core.consume_activation_token(tok_view_dead, 1, MonoTime::from_nanos(5_100)),
        ActivationOutcome::HighlightOnly(ActivationError::SessionClosed)
    );

    // 6. Closing issuer session retires live token via on_session_closed -> SessionClosed.
    send_call_ok(
        &mut core,
        app1,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 1,
            new_id: oid(6),
            version: 2,
        },
        0,
        0,
    );
    send_call_ok(
        &mut core,
        app1,
        ObjectId::SESSION,
        Request::CreateAppView {
            queued_before: 1,
            new_id: oid(7),
            version: 2,
            surface: oid(6),
        },
        0,
        0,
    );
    // Focus moved to app1's new view (view 4). Issue token targeting app2 (view 2), then close app1.
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(4)));
    let tok_sess_dead = core
        .issue_activation_token(app1, 2, MonoTime::from_nanos(6_000))
        .expect("token issued by app1 for app2");
    core.close_session(app1);
    assert_eq!(
        core.consume_activation_token(tok_sess_dead, 2, MonoTime::from_nanos(6_100)),
        ActivationOutcome::HighlightOnly(ActivationError::SessionClosed)
    );
}

#[test]
fn near_quota_popup_and_dialog_rejection_keeps_wm_and_server_in_sync() {
    // Tight buffer-byte quota: fits 1 main AppView (320x240 = 307,200 B) + 1 small 40x40 popup (6,400 B),
    // leaving insufficient headroom for a second 40x40 popup or a full-output dialog.
    let mut cfg = ServerConfig::v0_v2(Epoch::new(1));
    cfg.output_width = 320;
    cfg.output_height = 240;
    let tight = SessionQuotas {
        max_surfaces: 16,
        max_views: 8,
        max_buffers: 8,
        max_buffer_bytes: 320 * 240 * 4 + 40 * 40 * 4 + 4_000,
    };
    let pt =
        PolicyTable::new(cfg.quotas).with_peer(PeerId(1), SessionRole::APPLICATION, Some(tight));
    let mut core = ServerCore::new(cfg, 4, &[], pt, FullscreenPolicy::new(320, 240)).unwrap();
    let app = core.open_session(PeerId(1)).unwrap();
    let _ = establish_version(&mut core, app, 2);

    send_call_ok(
        &mut core,
        app,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(2),
            version: 2,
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
            version: 2,
            surface: oid(2),
        },
        0,
        0,
    );
    // Create live popup p1 (40x40 = 6,400 B) -> succeeds and takes focus (view 2).
    send_call_ok(
        &mut core,
        app,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(4),
            version: 2,
        },
        0,
        0,
    );
    send_call_ok(
        &mut core,
        app,
        ObjectId::SESSION,
        Request::CreatePopup {
            queued_before: 0,
            new_id: oid(5),
            version: 1,
            surface: oid(4),
            parent: oid(2),
            anchor_x: 10,
            anchor_y: 10,
            anchor_width: 20,
            anchor_height: 20,
            width: 40,
            height: 40,
        },
        0,
        0,
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(2)));
    let p1_rect_before = core
        .scene()
        .view(kosmo_scene::ViewKey::new(2))
        .and_then(|v| v.placement)
        .map(|p| p.rect);

    // Attempting to enlarge p1 via Popup.Reposition past accounted creation bytes (80x80 > 40x40)
    // is rejected with QuotaExceeded(BufferBytes) without mutating WM or scene.
    send_call_err(
        &mut core,
        app,
        oid(5),
        Request::PopupReposition {
            queued_before: 0,
            anchor_x: 20,
            anchor_y: 20,
            anchor_width: 20,
            anchor_height: 20,
            width: 80,
            height: 80,
        },
        0,
        0,
        CallError::QuotaExceeded,
        QuotaKind::BufferBytes.code(),
    );
    assert_eq!(
        core.scene()
            .view(kosmo_scene::ViewKey::new(2))
            .and_then(|v| v.placement)
            .map(|p| p.rect),
        p1_rect_before
    );

    // Attempting a second 40x40 sibling popup OR a Dialog exceeds remaining quota BEFORE WM
    // runs, so existing popup p1 stays live and synchronized in BOTH ServerCore and FullscreenPolicy.
    send_call_ok(
        &mut core,
        app,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(6),
            version: 2,
        },
        0,
        0,
    );
    send_call_err(
        &mut core,
        app,
        ObjectId::SESSION,
        Request::CreatePopup {
            queued_before: 0,
            new_id: oid(7),
            version: 1,
            surface: oid(6),
            parent: oid(2),
            anchor_x: 40,
            anchor_y: 40,
            anchor_width: 20,
            anchor_height: 20,
            width: 40,
            height: 40,
        },
        0,
        0,
        CallError::QuotaExceeded,
        QuotaKind::BufferBytes.code(),
    );
    send_call_err(
        &mut core,
        app,
        ObjectId::SESSION,
        Request::CreateDialog {
            queued_before: 0,
            new_id: oid(7),
            version: 2,
            surface: oid(6),
            parent: oid(3).get(),
            modal: true,
        },
        0,
        0,
        CallError::QuotaExceeded,
        QuotaKind::BufferBytes.code(),
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(2)));
    assert_eq!(core.scene().view_count(), 2);

    // Prove FullscreenPolicy still tracks p1 cleanly: Back dismisses p1 and restores focus to app (view 1) with 0 rejections.
    core.trigger_policy_global_key(
        HidUsage::new(0x07, 0x29),
        PolicyGlobalKey::Back,
        MonoTime::from_nanos(10_000),
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(1)));
    assert_eq!(core.scene().view_count(), 1);
    assert_eq!(core.policy_rejections(), 0);
}

#[test]
fn shell_owned_popup_never_becomes_foreground_or_stop_target() {
    let (mut core, app1, _app2, shell) = v2_server_with_reserved(24);
    send_call_ok(
        &mut core,
        app1,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(2),
            version: 2,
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
            version: 2,
            surface: oid(2),
        },
        0,
        0,
    );
    send_call_ok(
        &mut core,
        shell,
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: InterfaceId::ShellManager.number(),
            version: 2,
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
            version: 2,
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
            version: 2,
            surface: oid(3),
            role: ShellSurfaceRole::StatusBar,
        }),
        0,
        0,
    );
    let _ = drain_decoded_events(&mut core, shell);

    // Shell creates a popup (view 3) anchored on its own StatusBar surface (oid(3)).
    send_call_ok(
        &mut core,
        shell,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(5),
            version: 2,
        },
        0,
        0,
    );
    send_call_ok(
        &mut core,
        shell,
        ObjectId::SESSION,
        Request::CreatePopup {
            queued_before: 0,
            new_id: oid(6),
            version: 1,
            surface: oid(5),
            parent: oid(3),
            anchor_x: 10,
            anchor_y: 4,
            anchor_width: 40,
            anchor_height: 16,
            width: 80,
            height: 40,
        },
        0,
        0,
    );

    // Live ViewAppeared reports ShellViewRole::Shell, and foreground stays app1 (NEVER shell).
    let live_evts = drain_decoded_events(&mut core, shell);
    assert!(live_evts.contains(&(
        oid(2),
        Event::Shell(ShellEvent::ViewAppeared {
            view_id: 3,
            session_id: shell.0,
            role: ShellViewRole::Shell,
        })
    )));
    assert_eq!(
        core.focus().foreground(),
        Some(kosmo_focus::SessionKey::new(app1.0))
    );

    // FocusView on shell's own popup moves keyboard focus to view 3 while keeping foreground on app1.
    send_call_ok(
        &mut core,
        shell,
        oid(2),
        Request::Shell(ShellRequest::FocusView {
            queued_before: 0,
            view_id: 3,
        }),
        0,
        0,
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(3)));
    assert_eq!(
        core.focus().foreground(),
        Some(kosmo_focus::SessionKey::new(app1.0))
    );
    // ActivateView rejects shell-owned popup with InvalidArgument.
    send_call_err(
        &mut core,
        shell,
        oid(2),
        Request::Shell(ShellRequest::ActivateView {
            queued_before: 0,
            view_id: 3,
        }),
        0,
        0,
        CallError::InvalidArgument,
        0,
    );
    // RequestStop(session_id=0) targets foreground app1 (PeerId(1)), never shell (PeerId(3)).
    send_call_ok(
        &mut core,
        shell,
        oid(2),
        Request::Shell(ShellRequest::RequestStop {
            queued_before: 0,
            session_id: 0,
            scope: ShellStopScope::FocusedJobs,
        }),
        0,
        0,
    );
    let stops = core.drain_pending_stop_requests();
    assert_eq!(stops.len(), 1);
    assert_eq!(stops[0].peer, PeerId(1));

    // Rebinding ShellManager reports the exact same ShellViewRole::Shell in its snapshot.
    send_queued(
        &mut core,
        shell,
        oid(2),
        Request::Shell(ShellRequest::DestroyManager),
    );
    let _ = drain_decoded_events(&mut core, shell);
    send_call_ok(
        &mut core,
        shell,
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 1,
            interface: InterfaceId::ShellManager.number(),
            version: 2,
            new_id: oid(7),
        },
        0,
        0,
    );
    let snap_evts = drain_decoded_events(&mut core, shell);
    assert!(snap_evts.contains(&(
        oid(7),
        Event::Shell(ShellEvent::ViewAppeared {
            view_id: 3,
            session_id: shell.0,
            role: ShellViewRole::Shell,
        })
    )));
}

#[test]
fn focus_view_on_modal_blocked_parent_redirects_to_topmost_modal() {
    let (mut core, app1, app2, shell) = v2_server_with_reserved(0);
    for app in [app1, app2] {
        send_call_ok(
            &mut core,
            app,
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 0,
                new_id: oid(2),
                version: 2,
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
                version: 2,
                surface: oid(2),
            },
            0,
            0,
        );
    }
    send_call_ok(
        &mut core,
        shell,
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: InterfaceId::ShellManager.number(),
            version: 2,
            new_id: oid(2),
        },
        0,
        0,
    );
    // Activate app1 (view 1) and open a TaskModal dialog (view 3) parented to app1.
    send_call_ok(
        &mut core,
        shell,
        oid(2),
        Request::Shell(ShellRequest::ActivateView {
            queued_before: 0,
            view_id: 1,
        }),
        0,
        0,
    );
    send_call_ok(
        &mut core,
        app1,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(4),
            version: 2,
        },
        0,
        0,
    );
    send_call_ok(
        &mut core,
        app1,
        ObjectId::SESSION,
        Request::CreateDialog {
            queued_before: 0,
            new_id: oid(5),
            version: 2,
            surface: oid(4),
            parent: oid(3).get(),
            modal: true,
        },
        0,
        0,
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(3)));

    // Case A: Modal dialog (view 3) ALREADY holds focus -> FocusView(1) and
    // transfer_focus_from_shell(1, gen) must keep focus on modal dialog 3 even
    // though FullscreenPolicy emits no SetFocus when self.focused == Some(3).
    send_call_ok(
        &mut core,
        shell,
        oid(2),
        Request::Shell(ShellRequest::FocusView {
            queued_before: 0,
            view_id: 1,
        }),
        0,
        0,
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(3)));
    let cur_gen = core.focus().generation();
    // Redirects view 1 -> modal dialog 3, which is already the focus holder.
    assert_eq!(
        core.transfer_focus_from_shell(1, cur_gen),
        Err(kosmo_focus::Rejection::TargetIsHolder)
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(3)));

    // Case B: Shell focuses its own StatusBar (view 4) while WM's internal
    // self.focused stays on modal dialog 3; subsequent FocusView(1) targeting
    // the modal-blocked parent MUST redirect to modal dialog 3, never view 1.
    send_call_ok(
        &mut core,
        shell,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(3),
            version: 2,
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
            version: 2,
            surface: oid(3),
            role: ShellSurfaceRole::StatusBar,
        }),
        0,
        0,
    );
    send_call_ok(
        &mut core,
        shell,
        oid(2),
        Request::Shell(ShellRequest::FocusView {
            queued_before: 0,
            view_id: 4,
        }),
        0,
        0,
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(4)));
    send_call_ok(
        &mut core,
        shell,
        oid(2),
        Request::Shell(ShellRequest::FocusView {
            queued_before: 0,
            view_id: 1,
        }),
        0,
        0,
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(3)));
    assert_eq!(
        core.focus().foreground(),
        Some(kosmo_focus::SessionKey::new(app1.0))
    );

    // Case C: Activation token issued while StatusBar holds focus targeting
    // modal-blocked parent 1 must also redirect to topmost modal dialog 3.
    send_call_ok(
        &mut core,
        shell,
        oid(2),
        Request::Shell(ShellRequest::FocusView {
            queued_before: 0,
            view_id: 4,
        }),
        0,
        0,
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(4)));
    let tok = core
        .issue_activation_token(shell, 1, MonoTime::from_nanos(50_000))
        .expect("focused shell issues activation token for app1 view 1");
    assert_eq!(
        core.consume_activation_token(tok, 1, MonoTime::from_nanos(50_000)),
        ActivationOutcome::FocusGranted {
            target_view: 3,
            target_session: app1,
        }
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(3)));

    // Switch away to app2 (view 2), then call FocusView targeting modal-blocked parent app1 (view 1).
    send_call_ok(
        &mut core,
        shell,
        oid(2),
        Request::Shell(ShellRequest::FocusView {
            queued_before: 0,
            view_id: 2,
        }),
        0,
        0,
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(2)));

    send_call_ok(
        &mut core,
        shell,
        oid(2),
        Request::Shell(ShellRequest::FocusView {
            queued_before: 0,
            view_id: 1,
        }),
        0,
        0,
    );
    // Focus MUST resolve to topmost TaskModal dialog (view 3), never the modal-blocked parent view 1.
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(3)));
    assert_eq!(
        core.focus().foreground(),
        Some(kosmo_focus::SessionKey::new(app1.0))
    );

    // Case D: A live popup parented to modal dialog 3 remains directly focusable
    // and is NOT redirected back down to dialog 3.
    send_call_ok(
        &mut core,
        app1,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(6),
            version: 2,
        },
        0,
        0,
    );
    send_call_ok(
        &mut core,
        app1,
        ObjectId::SESSION,
        Request::CreatePopup {
            queued_before: 0,
            new_id: oid(7),
            version: 1,
            surface: oid(6),
            parent: oid(4),
            anchor_x: 10,
            anchor_y: 10,
            anchor_width: 20,
            anchor_height: 20,
            width: 40,
            height: 30,
        },
        0,
        0,
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(5)));
    send_call_ok(
        &mut core,
        shell,
        oid(2),
        Request::Shell(ShellRequest::FocusView {
            queued_before: 0,
            view_id: 5,
        }),
        0,
        0,
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(5)));
    assert_eq!(core.policy_rejections(), 0);

    // Case E: Hiding focused StatusBar (view 4) falls back via
    // restore_fallback_focus_after_shell to topmost modal dialog 3, never blocked parent 1.
    send_call_ok(
        &mut core,
        shell,
        oid(2),
        Request::Shell(ShellRequest::FocusView {
            queued_before: 0,
            view_id: 4,
        }),
        0,
        0,
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(4)));
    send_call_ok(
        &mut core,
        shell,
        oid(4),
        Request::Shell(ShellRequest::SetVisible {
            queued_before: 0,
            visible: false,
        }),
        0,
        0,
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(3)));
    assert_eq!(core.policy_rejections(), 0);
}

#[test]
fn destroying_parent_app_view_reroots_surviving_dialogs_independently() {
    // app1 creates AppView(1), modeless Dialog(3) and TaskModal Dialog(4) both parented to 1.
    // Destroying AppView(1) re-roots 3 and 4 into independent standalone tasks matching WM, so:
    //  1. FocusView(3) focuses 3 (no longer blocked by modal 4).
    //  2. Opening TaskModal Dialog(5) under 3 redirects FocusView(3) -> 5 while FocusView(4) stays on 4.
    let (mut core, app1, _app2, shell) = v2_server_with_reserved(0);
    send_call_ok(
        &mut core,
        app1,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(2),
            version: 2,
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
            version: 2,
            surface: oid(2),
        },
        0,
        0,
    );
    send_call_ok(
        &mut core,
        shell,
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: InterfaceId::ShellManager.number(),
            version: 2,
            new_id: oid(2),
        },
        0,
        0,
    );
    // Modeless dialog (view 2) parented to AppView(1).
    send_call_ok(
        &mut core,
        app1,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(4),
            version: 2,
        },
        0,
        0,
    );
    send_call_ok(
        &mut core,
        app1,
        ObjectId::SESSION,
        Request::CreateDialog {
            queued_before: 0,
            new_id: oid(5),
            version: 2,
            surface: oid(4),
            parent: oid(3).get(),
            modal: false,
        },
        0,
        0,
    );
    // TaskModal dialog (view 3) also parented to AppView(1).
    send_call_ok(
        &mut core,
        app1,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(6),
            version: 2,
        },
        0,
        0,
    );
    send_call_ok(
        &mut core,
        app1,
        ObjectId::SESSION,
        Request::CreateDialog {
            queued_before: 0,
            new_id: oid(7),
            version: 2,
            surface: oid(6),
            parent: oid(3).get(),
            modal: true,
        },
        0,
        0,
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(3)));

    // Before destroying parent AppView(1), FocusView(modeless 2) redirects to modal 3.
    send_call_ok(
        &mut core,
        shell,
        oid(2),
        Request::Shell(ShellRequest::FocusView {
            queued_before: 0,
            view_id: 2,
        }),
        0,
        0,
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(3)));

    // Destroy parent AppView(1) -> modeless 2 and modal 3 become independent root tasks.
    send_queued(&mut core, app1, oid(3), Request::AppViewDestroy);
    send_call_ok(
        &mut core,
        shell,
        oid(2),
        Request::Shell(ShellRequest::FocusView {
            queued_before: 0,
            view_id: 2,
        }),
        0,
        0,
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(2)));

    // Open TaskModal dialog (view 4) parented to now-standalone modeless dialog 2.
    send_call_ok(
        &mut core,
        app1,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 1,
            new_id: oid(8),
            version: 2,
        },
        0,
        0,
    );
    send_call_ok(
        &mut core,
        app1,
        ObjectId::SESSION,
        Request::CreateDialog {
            queued_before: 1,
            new_id: oid(9),
            version: 2,
            surface: oid(8),
            parent: oid(5).get(),
            modal: true,
        },
        0,
        0,
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(4)));

    // FocusView(2) redirects to its new modal child 4, while FocusView(3) focuses independent modal 3.
    send_call_ok(
        &mut core,
        shell,
        oid(2),
        Request::Shell(ShellRequest::FocusView {
            queued_before: 0,
            view_id: 2,
        }),
        0,
        0,
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(4)));
    send_call_ok(
        &mut core,
        shell,
        oid(2),
        Request::Shell(ShellRequest::FocusView {
            queued_before: 0,
            view_id: 3,
        }),
        0,
        0,
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(3)));
    assert_eq!(core.policy_rejections(), 0);
}

#[test]
fn hiding_or_demoting_parent_syncs_dismissed_popups_with_policy() {
    for mode in ["hide", "demote_layer", "demote_placement"] {
        let (mut core, app1, _app2, shell) = v2_server_with_reserved(0);
        send_call_ok(
            &mut core,
            app1,
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 0,
                new_id: oid(2),
                version: 2,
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
                version: 2,
                surface: oid(2),
            },
            0,
            0,
        );
        send_call_ok(
            &mut core,
            shell,
            ObjectId::SESSION,
            Request::Bind {
                queued_before: 0,
                interface: InterfaceId::ShellManager.number(),
                version: 2,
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
                version: 2,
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
                version: 2,
                surface: oid(3),
                role: ShellSurfaceRole::Overlay,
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
                version: 2,
            },
            0,
            0,
        );
        send_call_ok(
            &mut core,
            shell,
            ObjectId::SESSION,
            Request::CreatePopup {
                queued_before: 0,
                new_id: oid(6),
                version: 1,
                surface: oid(5),
                parent: oid(3),
                anchor_x: 10,
                anchor_y: 10,
                anchor_width: 40,
                anchor_height: 20,
                width: 80,
                height: 40,
            },
            0,
            0,
        );
        assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(3)));

        match mode {
            "hide" => send_call_ok(
                &mut core,
                shell,
                oid(4),
                Request::Shell(ShellRequest::SetVisible {
                    queued_before: 0,
                    visible: false,
                }),
                0,
                0,
            ),
            "demote_layer" => send_call_ok(
                &mut core,
                shell,
                oid(4),
                Request::Shell(ShellRequest::SetLayer {
                    queued_before: 0,
                    layer: ShellLayer::Background,
                }),
                0,
                0,
            ),
            "demote_placement" => send_call_ok(
                &mut core,
                shell,
                oid(4),
                Request::Shell(ShellRequest::SetPlacementV2 {
                    queued_before: 0,
                    layer: ShellLayer::Background,
                    x: 0,
                    y: 0,
                    width: 800,
                    height: 480,
                    output_id: 0,
                }),
                0,
                0,
            ),
            _ => unreachable!(),
        }

        // Popup was dismissed in BOTH ServerCore and FullscreenPolicy: subsequent Back must NOT
        // be eaten by a ghost popup and must emit ReturnHome directly with 0 policy rejections.
        assert_eq!(
            core.scene().view(kosmo_scene::ViewKey::new(3)),
            None,
            "{mode}"
        );
        core.trigger_policy_global_key(
            HidUsage::new(0x07, 0x29),
            PolicyGlobalKey::Back,
            MonoTime::from_nanos(20_000),
        );
        assert_eq!(
            core.drain_navigation_actions(),
            vec![NavigationAction::ReturnHome],
            "{mode}: ghost popup must not swallow Back"
        );
        assert_eq!(core.policy_rejections(), 0, "{mode}");
    }
}

#[test]
fn shell_surface_v1_preserves_opaque_copy_and_legacy_role_dispatch() {
    let mut cfg = ServerConfig::v0_v2(Epoch::new(1));
    cfg.output_width = 320;
    cfg.output_height = 240;
    let pt = PolicyTable::new(cfg.quotas).with_peer(PeerId(1), SessionRole::SHELL, None);
    let mut core = ServerCore::new(cfg, 4, &[], pt, FullscreenPolicy::new(320, 240)).unwrap();
    let shell = core.open_session(PeerId(1)).unwrap();
    let _ = establish_version(&mut core, shell, 2);
    send_call_ok(
        &mut core,
        shell,
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: InterfaceId::ShellManager.number(),
            version: 2,
            new_id: oid(2),
        },
        0,
        0,
    );

    // v1 ShellSurface with Overlay and Background roles keeps 0.1 ViewCreated(Shell) -> Layer::Shell.
    for (idx, role) in [ShellSurfaceRole::Overlay, ShellSurfaceRole::Background]
        .into_iter()
        .enumerate()
    {
        let base = u32::try_from(idx * 2 + 3).unwrap();
        send_call_ok(
            &mut core,
            shell,
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 0,
                new_id: oid(base),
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
                new_id: oid(base + 1),
                version: 1,
                surface: oid(base),
                role,
            }),
            0,
            0,
        );
        let vk = kosmo_scene::ViewKey::new(u64::try_from(idx + 1).unwrap());
        let placement = core
            .scene()
            .view(vk)
            .and_then(|v| v.placement)
            .expect("v1 shell surface placed");
        assert_eq!(placement.layer, Layer::Shell);
        let copy = core
            .private_copies()
            .get(ViewId::new(vk.get()))
            .expect("v1 shell surface private copy allocated");
        assert_eq!(&copy.bytes()[..4], &[0, 0, 0, 255]);
    }

    // v2 ShellSurface with Overlay/Background dispatches v2 Overlay / Background layers.
    send_call_ok(
        &mut core,
        shell,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(10),
            version: 2,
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
            new_id: oid(11),
            version: 2,
            surface: oid(10),
            role: ShellSurfaceRole::Overlay,
        }),
        0,
        0,
    );
    assert_eq!(
        core.scene()
            .view(kosmo_scene::ViewKey::new(3))
            .and_then(|v| v.placement)
            .map(|p| p.layer),
        Some(Layer::Overlay)
    );
    let v2_copy = core
        .private_copies()
        .get(ViewId::new(3))
        .expect("v2 overlay private copy allocated");
    assert_eq!(&v2_copy.bytes()[..4], &[0, 0, 0, 0]);
}

#[test]
fn stalled_shell_reserved_queue_stays_bounded_and_pong_respects_overdue_pings() {
    let (mut core, app1, _app2, shell) = v2_server_with_reserved(0);
    core.set_view_unresponsive_timeout_ns(1_000_000);
    send_call_ok(
        &mut core,
        shell,
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: InterfaceId::ShellManager.number(),
            version: 2,
            new_id: oid(2),
        },
        0,
        0,
    );
    let _ = drain_decoded_events(&mut core, shell);

    // 1. Stalled shell stops reading while app1 repeatedly creates and destroys 100 dialogs.
    //    Reserved shell event queue stays strictly bounded (<= MAX_RESERVED_SHELL_EVENTS) and flags overflow.
    let mut next_id = 2_u32;
    let mut qb = 0_u64;
    for _ in 0..100 {
        let s_id = oid(next_id);
        let d_id = oid(next_id + 1);
        next_id += 2;
        send_call_ok(
            &mut core,
            app1,
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: qb,
                new_id: s_id,
                version: 2,
            },
            0,
            0,
        );
        send_call_ok(
            &mut core,
            app1,
            ObjectId::SESSION,
            Request::CreateDialog {
                queued_before: qb,
                new_id: d_id,
                version: 2,
                surface: s_id,
                parent: 0,
                modal: false,
            },
            0,
            0,
        );
        let _ = drain_decoded_events(&mut core, app1);
        send_queued(&mut core, app1, d_id, Request::AppViewDestroy);
        send_queued(&mut core, app1, s_id, Request::SurfaceDestroy);
        qb += 2;
    }
    assert!(core.shell_events_overflowed(shell));
    assert!(
        core.queued_event_count(shell) <= MAX_RESERVED_SHELL_EVENTS,
        "reserved shell queue exceeded hard bound: {}",
        core.queued_event_count(shell)
    );
    // Drain stalled shell and rebind ShellManager -> overflow flag clears cleanly.
    let _ = drain_decoded_events(&mut core, shell);
    send_queued(
        &mut core,
        shell,
        oid(2),
        Request::Shell(ShellRequest::DestroyManager),
    );
    send_call_ok(
        &mut core,
        shell,
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 1,
            interface: InterfaceId::ShellManager.number(),
            version: 2,
            new_id: oid(3),
        },
        0,
        0,
    );
    assert!(!core.shell_events_overflowed(shell));
    let _ = drain_decoded_events(&mut core, shell);

    // 2. Pong for a newer ping must NOT clear unresponsive while an older ping is still overdue.
    let s_live = oid(next_id);
    let v_live = oid(next_id + 1);
    send_call_ok(
        &mut core,
        app1,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: qb,
            new_id: s_live,
            version: 2,
        },
        0,
        0,
    );
    send_call_ok(
        &mut core,
        app1,
        ObjectId::SESSION,
        Request::CreateAppView {
            queued_before: qb,
            new_id: v_live,
            version: 2,
            surface: s_live,
        },
        0,
        0,
    );
    let _ = drain_decoded_events(&mut core, shell);
    assert!(core.send_ping_at(app1, MonoTime::from_nanos(100)));
    assert!(core.send_ping_at(app1, MonoTime::from_nanos(1_500_000)));
    let app_evts = drain_decoded_events(&mut core, app1);
    let pings: Vec<u32> = app_evts
        .iter()
        .filter_map(|(_, e)| match *e {
            Event::Ping { serial } => Some(serial),
            _ => None,
        })
        .collect();
    assert_eq!(pings.len(), 2);
    assert_eq!(
        core.refresh_view_liveness(MonoTime::from_nanos(1_600_000)),
        1
    );
    let _ = drain_decoded_events(&mut core, shell);

    // Acking only the newer ping (pings[1]) leaves overdue pings[0] pending -> NO ViewRecovered yet.
    send_queued(
        &mut core,
        app1,
        ObjectId::SESSION,
        Request::Pong { serial: pings[1] },
    );
    assert!(
        !drain_decoded_events(&mut core, shell)
            .iter()
            .any(|(_, e)| matches!(e, Event::Shell(ShellEvent::ViewRecovered { .. })))
    );
    // Acking overdue pings[0] now emits ViewRecovered once.
    send_queued(
        &mut core,
        app1,
        ObjectId::SESSION,
        Request::Pong { serial: pings[0] },
    );
    assert!(
        drain_decoded_events(&mut core, shell)
            .iter()
            .any(|(_, e)| matches!(e, Event::Shell(ShellEvent::ViewRecovered { .. })))
    );

    // 3. update_peer_policy clamps oversized quotas to core_max_quotas so open_session never hits CoreRejected.
    let huge = SessionQuotas {
        max_surfaces: 999_999,
        max_views: 999_999,
        max_buffers: 999_999,
        max_buffer_bytes: u64::MAX,
    };
    core.update_peer_policy(PeerId(77), SessionRole::APPLICATION, Some(huge));
    let opened = core
        .open_session(PeerId(77))
        .expect("clamped quotas must open cleanly");
    assert!(core.session(opened).is_some());
}

#[test]
fn dialog_and_clamped_popup_enlargement_within_upper_bound_keeps_policy_synced() {
    // 1. Dialog created under a horizontal 50/50 split + 24px StatusBar starts smaller than
    //    full-output, then legitimately enlarges twice: first when the page split is cleared,
    //    and again when the StatusBar is destroyed. Both enlargements stay inside the full-output
    //    upper bound reserved at CreateDialog time -> 0 policy rejections, scene & PrivateCopies match.
    let (mut core, app1, app2, shell) = v2_server_with_reserved(0);
    for app in [app1, app2] {
        send_call_ok(
            &mut core,
            app,
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 0,
                new_id: oid(2),
                version: 2,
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
                version: 2,
                surface: oid(2),
            },
            0,
            0,
        );
    }
    send_call_ok(
        &mut core,
        shell,
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: InterfaceId::ShellManager.number(),
            version: 2,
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
            version: 2,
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
            version: 2,
            surface: oid(3),
            role: ShellSurfaceRole::StatusBar,
        }),
        0,
        0,
    );
    // 50/50 split on 800x456 app area (24px top status bar): slot 0 = (0, 24, 400, 456).
    let layout = PageLayoutSpec::new(
        PageSplit::Horizontal {
            left_weight: 1,
            right_weight: 1,
        },
        [Some(PolicyViewId(1)), Some(PolicyViewId(2)), None, None],
    );
    core.set_page_layout(Some(layout)).unwrap();
    send_call_ok(
        &mut core,
        app1,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(4),
            version: 2,
        },
        0,
        0,
    );
    send_call_ok(
        &mut core,
        app1,
        ObjectId::SESSION,
        Request::CreateDialog {
            queued_before: 0,
            new_id: oid(5),
            version: 2,
            surface: oid(4),
            parent: oid(3).get(),
            modal: true,
        },
        0,
        0,
    );
    // Initial dialog (view 4) centered in 400x456 at y=24: w=300, h=273, x=50, y=115.
    let dlg_vk = kosmo_scene::ViewKey::new(4);
    assert_eq!(
        core.scene()
            .view(dlg_vk)
            .and_then(|v| v.placement)
            .map(|p| p.rect),
        Some(Rect::new(50, 115, 300, 273))
    );
    assert_eq!(
        core.private_copies()
            .get(ViewId::new(4))
            .map(|fb| (fb.desc().width(), fb.desc().height())),
        Some((300, 273))
    );

    // Clear split -> dialog enlarges to centered in 800x456 at y=24: w=600, h=273, x=100, y=115.
    core.set_page_layout(None).unwrap();
    assert_eq!(core.policy_rejections(), 0);
    assert_eq!(
        core.scene()
            .view(dlg_vk)
            .and_then(|v| v.placement)
            .map(|p| p.rect),
        Some(Rect::new(100, 115, 600, 273))
    );
    assert_eq!(
        core.private_copies()
            .get(ViewId::new(4))
            .map(|fb| (fb.desc().width(), fb.desc().height())),
        Some((600, 273))
    );

    // Destroy StatusBar -> dialog enlarges again to centered in 800x480: w=600, h=288, x=100, y=96.
    send_queued(
        &mut core,
        shell,
        oid(4),
        Request::Shell(ShellRequest::DestroySurface),
    );
    assert_eq!(core.policy_rejections(), 0);
    assert_eq!(
        core.scene()
            .view(dlg_vk)
            .and_then(|v| v.placement)
            .map(|p| p.rect),
        Some(Rect::new(100, 96, 600, 288))
    );
    assert_eq!(
        core.private_copies()
            .get(ViewId::new(4))
            .map(|fb| (fb.desc().width(), fb.desc().height())),
        Some((600, 288))
    );

    // 2. Clamped popup: on a 160x100 output with a 24px StatusBar (app area 160x76), a popup
    //    requesting 80x90 is initially clamped to 80x76 while accounting 80x90 in Surfaces.
    //    Destroying the StatusBar lets WM re-place it at its requested 80x90 with 0 rejections,
    //    and PopupReposition to 80x90 succeeds while enlarging past 80x90 (80x92) still fails
    //    with QuotaExceeded(BufferBytes).
    let mut small_cfg = ServerConfig::v0_v2(Epoch::new(1));
    small_cfg.output_width = 160;
    small_cfg.output_height = 100;
    let small_pt = PolicyTable::new(small_cfg.quotas)
        .with_peer(PeerId(1), SessionRole::APPLICATION, None)
        .with_peer(PeerId(2), SessionRole::SHELL, None);
    let mut small_core =
        ServerCore::new(small_cfg, 4, &[], small_pt, FullscreenPolicy::new(160, 100)).unwrap();
    let s_app = small_core.open_session(PeerId(1)).unwrap();
    let s_shell = small_core.open_session(PeerId(2)).unwrap();
    let _ = establish_version(&mut small_core, s_app, 2);
    let _ = establish_version(&mut small_core, s_shell, 2);
    send_call_ok(
        &mut small_core,
        s_app,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(2),
            version: 2,
        },
        0,
        0,
    );
    send_call_ok(
        &mut small_core,
        s_app,
        ObjectId::SESSION,
        Request::CreateAppView {
            queued_before: 0,
            new_id: oid(3),
            version: 2,
            surface: oid(2),
        },
        0,
        0,
    );
    send_call_ok(
        &mut small_core,
        s_shell,
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: InterfaceId::ShellManager.number(),
            version: 2,
            new_id: oid(2),
        },
        0,
        0,
    );
    send_call_ok(
        &mut small_core,
        s_shell,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(3),
            version: 2,
        },
        0,
        0,
    );
    send_call_ok(
        &mut small_core,
        s_shell,
        oid(2),
        Request::Shell(ShellRequest::CreateShellSurface {
            queued_before: 0,
            new_id: oid(4),
            version: 2,
            surface: oid(3),
            role: ShellSurfaceRole::StatusBar,
        }),
        0,
        0,
    );
    send_call_ok(
        &mut small_core,
        s_app,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(4),
            version: 2,
        },
        0,
        0,
    );
    send_call_ok(
        &mut small_core,
        s_app,
        ObjectId::SESSION,
        Request::CreatePopup {
            queued_before: 0,
            new_id: oid(5),
            version: 1,
            surface: oid(4),
            parent: oid(2),
            anchor_x: 10,
            anchor_y: 10,
            anchor_width: 20,
            anchor_height: 10,
            width: 80,
            height: 90,
        },
        0,
        0,
    );
    let pop_vk = kosmo_scene::ViewKey::new(3);
    assert_eq!(
        small_core
            .scene()
            .view(pop_vk)
            .and_then(|v| v.placement)
            .map(|p| (p.rect.width, p.rect.height)),
        Some((80, 76))
    );
    assert_eq!(
        small_core
            .private_copies()
            .get(ViewId::new(3))
            .map(|fb| (fb.desc().width(), fb.desc().height())),
        Some((80, 76))
    );

    // Destroy StatusBar -> app area grows to 160x100; popup enlarges to full requested 80x90.
    send_queued(
        &mut small_core,
        s_shell,
        oid(4),
        Request::Shell(ShellRequest::DestroySurface),
    );
    assert_eq!(small_core.policy_rejections(), 0);
    assert_eq!(
        small_core
            .scene()
            .view(pop_vk)
            .and_then(|v| v.placement)
            .map(|p| (p.rect.width, p.rect.height)),
        Some((80, 90))
    );
    assert_eq!(
        small_core
            .private_copies()
            .get(ViewId::new(3))
            .map(|fb| (fb.desc().width(), fb.desc().height())),
        Some((80, 90))
    );

    // Repositioning at original requested 80x90 succeeds, while 80x92 still fails QuotaExceeded.
    send_call_ok(
        &mut small_core,
        s_app,
        oid(5),
        Request::PopupReposition {
            queued_before: 0,
            anchor_x: 20,
            anchor_y: 4,
            anchor_width: 10,
            anchor_height: 6,
            width: 80,
            height: 90,
        },
        0,
        0,
    );
    assert_eq!(small_core.policy_rejections(), 0);
    send_call_err(
        &mut small_core,
        s_app,
        oid(5),
        Request::PopupReposition {
            queued_before: 0,
            anchor_x: 20,
            anchor_y: 4,
            anchor_width: 10,
            anchor_height: 6,
            width: 80,
            height: 92,
        },
        0,
        0,
        CallError::QuotaExceeded,
        QuotaKind::BufferBytes.code(),
    );
}

#[test]
fn shell_overlay_focus_routing_blocks_app_popups_and_restores_task_modal_once() {
    let (mut core, app1, app2, shell) = v2_server_with_reserved(24);

    // Bind Seat (oid 2) + Keyboard v2 (oid 3) on app1, app2, and shell so keyboard events route.
    for sess in [app1, app2, shell] {
        send_call_ok(
            &mut core,
            sess,
            ObjectId::SESSION,
            Request::Bind {
                queued_before: 0,
                interface: InterfaceId::Seat.number(),
                version: 2,
                new_id: oid(2),
            },
            0,
            0,
        );
        send_call_ok(
            &mut core,
            sess,
            oid(2),
            Request::SeatGetKeyboard {
                queued_before: 0,
                new_id: oid(3),
                version: 2,
            },
            0,
            0,
        );
    }

    // Create AppView on app1 (view 1: surf=oid 4, view=oid 5) and app2 (view 2: surf=oid 4, view=oid 5).
    for sess in [app1, app2] {
        send_call_ok(
            &mut core,
            sess,
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 0,
                new_id: oid(4),
                version: 2,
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
                new_id: oid(5),
                version: 2,
                surface: oid(4),
            },
            0,
            0,
        );
    }

    // Bind ShellManager v2 (oid 4) and create two ShellSurface overlays:
    // view 3 (surf=oid 5, obj=oid 6) and view 4 (surf=oid 7, obj=oid 8).
    send_call_ok(
        &mut core,
        shell,
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: InterfaceId::ShellManager.number(),
            version: 2,
            new_id: oid(4),
        },
        0,
        0,
    );
    for (surf, view) in [(oid(5), oid(6)), (oid(7), oid(8))] {
        send_call_ok(
            &mut core,
            shell,
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 0,
                new_id: surf,
                version: 2,
            },
            0,
            0,
        );
        send_call_ok(
            &mut core,
            shell,
            oid(4),
            Request::Shell(ShellRequest::CreateShellSurface {
                queued_before: 0,
                new_id: view,
                version: 2,
                surface: surf,
                role: ShellSurfaceRole::Overlay,
            }),
            0,
            0,
        );
    }

    // Activate app1 (view 1) as the opener; overlay creation must not have stolen focus.
    send_call_ok(
        &mut core,
        shell,
        oid(4),
        Request::Shell(ShellRequest::ActivateView {
            queued_before: 0,
            view_id: 1,
        }),
        0,
        0,
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(1)));
    assert_eq!(
        core.focus().foreground(),
        Some(kosmo_focus::SessionKey::new(app1.0))
    );

    // FocusView on shell overlay 1 (view 3): raises view 3 on Layer::Overlay, bumps FocusGen
    // by exactly +1, and keeps foreground on app1.
    let gen_before_focus = core.focus_generation().get();
    send_call_ok(
        &mut core,
        shell,
        oid(4),
        Request::Shell(ShellRequest::FocusView {
            queued_before: 0,
            view_id: 3,
        }),
        0,
        0,
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(3)));
    assert_eq!(core.focus_generation().get(), gen_before_focus + 1);
    assert_eq!(
        core.focus().foreground(),
        Some(kosmo_focus::SessionKey::new(app1.0))
    );
    assert_eq!(
        core.scene()
            .stacking_order(OutputKey::new(0), Layer::Overlay)
            .and_then(|order| order.last().copied()),
        Some(kosmo_scene::ViewKey::new(3))
    );

    // Server keyboard routing delivers key events to the focused shell overlay session
    // and leaks zero key events to background apps.
    let _ = drain_decoded_events(&mut core, app1);
    let _ = drain_decoded_events(&mut core, app2);
    let _ = drain_decoded_events(&mut core, shell);
    let key_x_press = KeyEvent {
        usage: HidUsage::new(0x07, 0x1B),
        meaning: KeyMeaning::Char('x'),
        mods: ModSet::EMPTY,
        action: KeyAction::Press,
        time: MonoTime::from_nanos(10_000),
        synthetic: false,
    };
    let key_x_release = KeyEvent {
        action: KeyAction::Release,
        time: MonoTime::from_nanos(11_000),
        ..key_x_press
    };
    core.send_key(key_x_press);
    core.send_key(key_x_release);
    let shell_keys: Vec<(ObjectId, KeyAction)> = drain_decoded_events(&mut core, shell)
        .into_iter()
        .filter_map(|(_, e)| match e {
            Event::KeyboardKeyV2 {
                surface,
                event:
                    KeyEvent {
                        meaning: KeyMeaning::Char('x'),
                        action,
                        ..
                    },
                ..
            } => Some((surface, action)),
            _ => None,
        })
        .collect();
    assert_eq!(
        shell_keys,
        vec![(oid(5), KeyAction::Press), (oid(5), KeyAction::Release)]
    );
    assert!(
        !drain_decoded_events(&mut core, app1)
            .into_iter()
            .any(|(_, e)| matches!(e, Event::KeyboardKeyV2 { .. })),
        "background app1 must receive zero keys while shell overlay is focused"
    );
    assert!(
        !drain_decoded_events(&mut core, app2)
            .into_iter()
            .any(|(_, e)| matches!(e, Event::KeyboardKeyV2 { .. })),
        "background app2 must receive zero keys while shell overlay is focused"
    );

    // Background app1 popup creation while shell overlay is focused fails with ParentNotFocused.
    send_call_ok(
        &mut core,
        app1,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(6),
            version: 2,
        },
        0,
        0,
    );
    let rej_before = core.policy_rejections();
    send_call_err(
        &mut core,
        app1,
        ObjectId::SESSION,
        Request::CreatePopup {
            queued_before: 0,
            new_id: oid(7),
            version: 1,
            surface: oid(6),
            parent: oid(4),
            anchor_x: 10,
            anchor_y: 10,
            anchor_width: 20,
            anchor_height: 20,
            width: 80,
            height: 40,
        },
        0,
        0,
        CallError::InvalidArgument,
        0,
    );
    assert_eq!(core.policy_rejections(), rej_before);
    assert!(core.scene().view(kosmo_scene::ViewKey::new(5)).is_none());
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(3)));

    // Background app1 creates a TaskModal dialog (view 6, since failed popup consumed key 5):
    // placed on Application layer without stealing focus or bumping FocusGen.
    let gen_before_modal = core.focus_generation().get();
    send_call_ok(
        &mut core,
        app1,
        ObjectId::SESSION,
        Request::CreateDialog {
            queued_before: 0,
            new_id: oid(7),
            version: 2,
            surface: oid(6),
            parent: oid(5).get(),
            modal: true,
        },
        0,
        0,
    );
    let modal_view_key = kosmo_focus::ViewKey::new(6);
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(3)));
    assert_eq!(core.focus_generation().get(), gen_before_modal);
    assert_eq!(
        core.focus().foreground(),
        Some(kosmo_focus::SessionKey::new(app1.0))
    );
    assert_eq!(
        core.scene()
            .stacking_order(OutputKey::new(0), Layer::Overlay)
            .and_then(|order| order.last().copied()),
        Some(kosmo_scene::ViewKey::new(3))
    );

    // Overlay 3 -> Overlay 4 handoff preserves app1 opener and bumps FocusGen by exactly +1.
    send_call_ok(
        &mut core,
        shell,
        oid(4),
        Request::Shell(ShellRequest::FocusView {
            queued_before: 0,
            view_id: 4,
        }),
        0,
        0,
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(4)));
    assert_eq!(core.focus_generation().get(), gen_before_modal + 1);
    assert_eq!(
        core.scene()
            .stacking_order(OutputKey::new(0), Layer::Overlay)
            .and_then(|order| order.last().copied()),
        Some(kosmo_scene::ViewKey::new(4))
    );

    // Hiding focused Overlay 4 restores focus directly to app1's TaskModal dialog with
    // exactly +1 FocusGen bump (single policy FocusHolderLost restore, zero double restore).
    let _ = drain_decoded_events(&mut core, app1);
    let gen_before_hide = core.focus_generation().get();
    send_call_ok(
        &mut core,
        shell,
        oid(8),
        Request::Shell(ShellRequest::SetVisible {
            queued_before: 0,
            visible: false,
        }),
        0,
        0,
    );
    assert_eq!(core.focus_holder(), Some(modal_view_key));
    assert_eq!(core.focus_generation().get(), gen_before_hide + 1);
    let enters_after_hide: Vec<ObjectId> = drain_decoded_events(&mut core, app1)
        .into_iter()
        .filter_map(|(_, e)| match e {
            Event::KeyboardEnter { surface, .. } => Some(surface),
            _ => None,
        })
        .collect();
    assert_eq!(enters_after_hide, vec![oid(6)]);

    // Re-show and focus Overlay 4, then destroy it: policy restores focus once to app1's
    // TaskModal dialog (DestroyView disappearance +1 and single policy SetFocus restore +1,
    // with zero second restore from server fallback).
    send_call_ok(
        &mut core,
        shell,
        oid(8),
        Request::Shell(ShellRequest::SetVisible {
            queued_before: 0,
            visible: true,
        }),
        0,
        0,
    );
    let gen_before_refocus = core.focus_generation().get();
    send_call_ok(
        &mut core,
        shell,
        oid(4),
        Request::Shell(ShellRequest::FocusView {
            queued_before: 0,
            view_id: 4,
        }),
        0,
        0,
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(4)));
    assert_eq!(core.focus_generation().get(), gen_before_refocus + 1);

    let _ = drain_decoded_events(&mut core, app1);
    let _ = drain_decoded_events(&mut core, shell);
    let gen_before_destroy = core.focus_generation().get();
    send_queued(
        &mut core,
        shell,
        oid(8),
        Request::Shell(ShellRequest::DestroySurface),
    );
    assert_eq!(core.focus_holder(), Some(modal_view_key));
    assert_eq!(core.focus_generation().get(), gen_before_destroy + 2);
    let enters_after_destroy: Vec<ObjectId> = drain_decoded_events(&mut core, app1)
        .into_iter()
        .filter_map(|(_, e)| match e {
            Event::KeyboardEnter { surface, .. } => Some(surface),
            _ => None,
        })
        .collect();
    assert_eq!(enters_after_destroy, vec![oid(6)]);

    // Keys now route back to app1's modal dialog surface and never to shell.
    let key_z = KeyEvent {
        usage: HidUsage::new(0x07, 0x1D),
        meaning: KeyMeaning::Char('z'),
        mods: ModSet::EMPTY,
        action: KeyAction::Press,
        time: MonoTime::from_nanos(20_000),
        synthetic: false,
    };
    core.send_key(key_z);
    assert!(
        drain_decoded_events(&mut core, app1)
            .into_iter()
            .any(|(_, e)| {
                matches!(
                    e,
                    Event::KeyboardKeyV2 {
                        surface,
                        event: KeyEvent {
                            meaning: KeyMeaning::Char('z'),
                            ..
                        },
                        ..
                    } if surface == oid(6)
                )
            })
    );
    assert!(
        !drain_decoded_events(&mut core, shell)
            .into_iter()
            .any(|(_, e)| matches!(e, Event::KeyboardKeyV2 { .. }))
    );

    // Focus remaining Overlay 3, then close shell session -> single policy restore back to modal.
    send_call_ok(
        &mut core,
        shell,
        oid(4),
        Request::Shell(ShellRequest::FocusView {
            queued_before: 1,
            view_id: 3,
        }),
        0,
        0,
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(3)));
    let _ = drain_decoded_events(&mut core, app1);
    let gen_before_close = core.focus_generation().get();
    core.close_session(shell);
    assert_eq!(core.focus_holder(), Some(modal_view_key));
    assert_eq!(core.focus_generation().get(), gen_before_close + 2);
    let enters_after_close: Vec<ObjectId> = drain_decoded_events(&mut core, app1)
        .into_iter()
        .filter_map(|(_, e)| match e {
            Event::KeyboardEnter { surface, .. } => Some(surface),
            _ => None,
        })
        .collect();
    assert_eq!(enters_after_close, vec![oid(6)]);
}

fn send_raw_request<P: WindowPolicy>(
    core: &mut ServerCore<P>,
    sess: ServerSessionId,
    target: ObjectId,
    req: Request,
) -> Option<Event> {
    let frame = encode_req(target, req);
    let step = core.send_request(sess, &frame, 0, 0);
    assert!(!step.closed);
    step.reply.map(|r| decode_session_evt(&r))
}

fn shell_overlay_and_bar_setup_with_policy<P: WindowPolicy>(
    policy: P,
) -> (
    ServerCore<P>,
    ServerSessionId,
    ServerSessionId,
    ServerSessionId,
) {
    let mut cfg = ServerConfig::v0_v2(Epoch::new(1));
    cfg.output_width = 800;
    cfg.output_height = 480;
    let pt = PolicyTable::new(cfg.quotas)
        .with_peer(PeerId(1), SessionRole::APPLICATION, None)
        .with_peer(PeerId(2), SessionRole::APPLICATION, None)
        .with_peer(PeerId(3), SessionRole::SHELL, None);
    let out_cfg = OutputConfig::new(Size::new(800, 480), Some(Rect::new(0, 0, 800, 24)));
    let mut core =
        ServerCore::new_with_output_configs(cfg, &[out_cfg], 8, &[], pt, policy).unwrap();
    let app1 = core.open_session(PeerId(1)).unwrap();
    let app2 = core.open_session(PeerId(2)).unwrap();
    let shell = core.open_session(PeerId(3)).unwrap();
    let _ = establish_version(&mut core, app1, 2);
    let _ = establish_version(&mut core, app2, 2);
    let _ = establish_version(&mut core, shell, 2);

    for sess in [app1, app2, shell] {
        send_call_ok(
            &mut core,
            sess,
            ObjectId::SESSION,
            Request::Bind {
                queued_before: 0,
                interface: InterfaceId::Seat.number(),
                version: 2,
                new_id: oid(2),
            },
            0,
            0,
        );
        send_call_ok(
            &mut core,
            sess,
            oid(2),
            Request::SeatGetKeyboard {
                queued_before: 0,
                new_id: oid(3),
                version: 2,
            },
            0,
            0,
        );
    }
    for sess in [app1, app2] {
        send_call_ok(
            &mut core,
            sess,
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 0,
                new_id: oid(4),
                version: 2,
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
                new_id: oid(5),
                version: 2,
                surface: oid(4),
            },
            0,
            0,
        );
    }
    send_call_ok(
        &mut core,
        shell,
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: InterfaceId::ShellManager.number(),
            version: 2,
            new_id: oid(4),
        },
        0,
        0,
    );
    for (surf, view, role) in [
        (oid(5), oid(6), ShellSurfaceRole::Overlay),
        (oid(7), oid(8), ShellSurfaceRole::StatusBar),
    ] {
        send_call_ok(
            &mut core,
            shell,
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 0,
                new_id: surf,
                version: 2,
            },
            0,
            0,
        );
        send_call_ok(
            &mut core,
            shell,
            oid(4),
            Request::Shell(ShellRequest::CreateShellSurface {
                queued_before: 0,
                new_id: view,
                version: 2,
                surface: surf,
                role,
            }),
            0,
            0,
        );
    }
    send_call_ok(
        &mut core,
        shell,
        oid(4),
        Request::Shell(ShellRequest::ActivateView {
            queued_before: 0,
            view_id: 1,
        }),
        0,
        0,
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(1)));
    (core, app1, app2, shell)
}

fn shell_overlay_and_bar_setup() -> (
    ServerCore<FullscreenPolicy>,
    ServerSessionId,
    ServerSessionId,
    ServerSessionId,
) {
    shell_overlay_and_bar_setup_with_policy(
        FullscreenPolicy::new(800, 480).with_trusted_reserved_height(24),
    )
}

fn focus_shell_view<P: WindowPolicy>(
    core: &mut ServerCore<P>,
    shell: ServerSessionId,
    view_id: u64,
) -> Option<Event> {
    send_raw_request(
        core,
        shell,
        oid(4),
        Request::Shell(ShellRequest::FocusView {
            queued_before: 0,
            view_id,
        }),
    )
}

fn keyboard_key_count<P: WindowPolicy>(core: &mut ServerCore<P>, sess: ServerSessionId) -> usize {
    drain_decoded_events(core, sess)
        .into_iter()
        .filter(|(_, e)| matches!(e, Event::KeyboardKeyV2 { .. } | Event::KeyboardKey { .. }))
        .count()
}

fn send_char_key<P: WindowPolicy>(core: &mut ServerCore<P>, c: char, t: u64) {
    let press = KeyEvent {
        usage: HidUsage::new(0x07, 0x1B),
        meaning: KeyMeaning::Char(c),
        mods: ModSet::EMPTY,
        action: KeyAction::Press,
        time: MonoTime::from_nanos(t),
        synthetic: false,
    };
    core.send_key(press);
    core.send_key(KeyEvent {
        action: KeyAction::Release,
        time: MonoTime::from_nanos(t + 1),
        ..press
    });
}

#[test]
fn shell_overlay_then_status_bar_focus_destroy_overlay_keeps_bar_focus() {
    let (mut core, _app1, _app2, shell) = shell_overlay_and_bar_setup();
    assert_eq!(
        focus_shell_view(&mut core, shell, 3),
        Some(Event::Reply {
            status: ReplyStatus::Ok,
            detail: 0,
        })
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(3)));
    assert_eq!(
        focus_shell_view(&mut core, shell, 4),
        Some(Event::Reply {
            status: ReplyStatus::Ok,
            detail: 0,
        })
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(4)));

    let gen_before = core.focus_generation().get();
    send_queued(
        &mut core,
        shell,
        oid(6),
        Request::Shell(ShellRequest::DestroySurface),
    );
    assert_eq!(
        core.focus_holder(),
        Some(kosmo_focus::ViewKey::new(4)),
        "destroying an unfocused overlay must not move server focus off the status bar"
    );
    assert_eq!(core.focus_generation().get(), gen_before);
}

#[test]
fn shell_overlay_then_status_bar_hidden_allows_restored_app_popup() {
    let (mut core, app1, _app2, shell) = shell_overlay_and_bar_setup();
    assert_eq!(
        focus_shell_view(&mut core, shell, 3),
        Some(Event::Reply {
            status: ReplyStatus::Ok,
            detail: 0,
        })
    );
    assert_eq!(
        focus_shell_view(&mut core, shell, 4),
        Some(Event::Reply {
            status: ReplyStatus::Ok,
            detail: 0,
        })
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(4)));

    send_call_ok(
        &mut core,
        shell,
        oid(8),
        Request::Shell(ShellRequest::SetVisible {
            queued_before: 0,
            visible: false,
        }),
        0,
        0,
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(1)));

    let _ = drain_decoded_events(&mut core, app1);
    send_char_key(&mut core, 'q', 50_000);
    assert_eq!(keyboard_key_count(&mut core, app1), 2);

    send_call_ok(
        &mut core,
        app1,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(6),
            version: 2,
        },
        0,
        0,
    );
    let reply = send_raw_request(
        &mut core,
        app1,
        ObjectId::SESSION,
        Request::CreatePopup {
            queued_before: 0,
            new_id: oid(7),
            version: 1,
            surface: oid(6),
            parent: oid(4),
            anchor_x: 10,
            anchor_y: 10,
            anchor_width: 20,
            anchor_height: 20,
            width: 80,
            height: 40,
        },
    );
    assert_eq!(
        reply,
        Some(Event::Reply {
            status: ReplyStatus::Ok,
            detail: 0,
        }),
        "app holding server keyboard focus must be able to open a popup"
    );
}

#[test]
fn background_app_new_view_does_not_steal_shell_overlay_focus() {
    let (mut core, _app1, app2, shell) = shell_overlay_and_bar_setup();
    assert_eq!(
        focus_shell_view(&mut core, shell, 3),
        Some(Event::Reply {
            status: ReplyStatus::Ok,
            detail: 0,
        })
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(3)));

    send_call_ok(
        &mut core,
        app2,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(6),
            version: 2,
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
            new_id: oid(7),
            version: 2,
            surface: oid(6),
        },
        0,
        0,
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(3)));
    assert_eq!(
        core.scene()
            .stacking_order(OutputKey::new(0), Layer::Overlay)
            .and_then(|order| order.last().copied()),
        Some(kosmo_scene::ViewKey::new(3))
    );

    let _ = drain_decoded_events(&mut core, app2);
    let _ = drain_decoded_events(&mut core, shell);
    send_char_key(&mut core, 'p', 60_000);
    assert_eq!(
        keyboard_key_count(&mut core, app2),
        0,
        "background app must receive zero keys while shell overlay holds focus"
    );
    assert_eq!(keyboard_key_count(&mut core, shell), 2);

    // Closing the overlay focuses the newly created background app view (view 5).
    send_queued(
        &mut core,
        shell,
        oid(6),
        Request::Shell(ShellRequest::DestroySurface),
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(5)));
}

#[test]
fn shell_overlay_child_popup_destroy_returns_focus_to_overlay() {
    let (mut core, _app1, _app2, shell) = shell_overlay_and_bar_setup();
    assert_eq!(
        focus_shell_view(&mut core, shell, 3),
        Some(Event::Reply {
            status: ReplyStatus::Ok,
            detail: 0,
        })
    );
    send_call_ok(
        &mut core,
        shell,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(9),
            version: 2,
        },
        0,
        0,
    );
    let create_reply = send_raw_request(
        &mut core,
        shell,
        ObjectId::SESSION,
        Request::CreatePopup {
            queued_before: 0,
            new_id: oid(10),
            version: 1,
            surface: oid(9),
            parent: oid(5),
            anchor_x: 10,
            anchor_y: 10,
            anchor_width: 20,
            anchor_height: 20,
            width: 80,
            height: 40,
        },
    );
    assert_eq!(
        create_reply,
        Some(Event::Reply {
            status: ReplyStatus::Ok,
            detail: 0,
        })
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(5)));

    let _ = send_raw_request(&mut core, shell, oid(10), Request::PopupDestroy);
    assert_eq!(
        core.focus_holder(),
        Some(kosmo_focus::ViewKey::new(3)),
        "closing an overlay child popup must return focus to the overlay"
    );

    // Destroying the overlay afterwards still restores focus to the saved app opener (view 1).
    send_queued(
        &mut core,
        shell,
        oid(6),
        Request::Shell(ShellRequest::DestroySurface),
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(1)));
}

#[test]
fn shell_overlay_close_keeps_opener_modeless_dialog_above_root_app() {
    let (mut core, app1, _app2, shell) = shell_overlay_and_bar_setup();
    assert_eq!(
        focus_shell_view(&mut core, shell, 3),
        Some(Event::Reply {
            status: ReplyStatus::Ok,
            detail: 0,
        })
    );
    send_call_ok(
        &mut core,
        app1,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(6),
            version: 2,
        },
        0,
        0,
    );
    send_call_ok(
        &mut core,
        app1,
        ObjectId::SESSION,
        Request::CreateDialog {
            queued_before: 0,
            new_id: oid(7),
            version: 2,
            surface: oid(6),
            parent: oid(5).get(),
            modal: false,
        },
        0,
        0,
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(3)));

    send_queued(
        &mut core,
        shell,
        oid(6),
        Request::Shell(ShellRequest::DestroySurface),
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(1)));
    let order = core
        .scene()
        .stacking_order(OutputKey::new(0), Layer::Application)
        .unwrap();
    let pos = |k: u64| {
        order
            .iter()
            .position(|v| *v == kosmo_scene::ViewKey::new(k))
    };
    assert!(
        pos(5) > pos(1),
        "modeless dialog (view 5) must stay above its root app view 1: pos5={:?}, pos1={:?}",
        pos(5),
        pos(1)
    );
}

#[test]
fn shell_overlay_explicit_clear_focus_not_overridden_by_server_fallback() {
    // 1. With FullscreenPolicy, closing the last running apps while an overlay holds focus
    // leaves no fallback target; hiding or destroying the overlay yields focus_holder == None.
    {
        let (mut core, app1, app2, shell) = shell_overlay_and_bar_setup();
        assert_eq!(
            focus_shell_view(&mut core, shell, 3),
            Some(Event::Reply {
                status: ReplyStatus::Ok,
                detail: 0,
            })
        );
        core.close_session(app1);
        core.close_session(app2);
        assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(3)));

        send_call_ok(
            &mut core,
            shell,
            oid(6),
            Request::Shell(ShellRequest::SetVisible {
                queued_before: 0,
                visible: false,
            }),
            0,
            0,
        );
        assert_eq!(core.focus_holder(), None);
        assert_eq!(core.focus().foreground(), None);

        send_call_ok(
            &mut core,
            shell,
            oid(6),
            Request::Shell(ShellRequest::SetVisible {
                queued_before: 0,
                visible: true,
            }),
            0,
            0,
        );
        assert_eq!(
            focus_shell_view(&mut core, shell, 3),
            Some(Event::Reply {
                status: ReplyStatus::Ok,
                detail: 0,
            })
        );
        send_queued(
            &mut core,
            shell,
            oid(6),
            Request::Shell(ShellRequest::DestroySurface),
        );
        assert_eq!(core.focus_holder(), None);
        assert_eq!(core.focus().foreground(), None);
    }

    // 2. With a policy that explicitly emits SetFocus { view: None } when a shell overlay
    // loses focus, is destroyed, or its session closes (even while app views remain alive),
    // the server must not override that decision with fallback focus restoration.
    struct ClearFocusOnShellExitPolicy {
        inner: FullscreenPolicy,
    }
    impl WindowPolicy for ClearFocusOnShellExitPolicy {
        fn handle(&mut self, event: PolicyEvent, out: &mut Vec<PolicyDecision>) {
            let start = out.len();
            self.inner.handle(event, out);
            let is_shell_exit = matches!(
                event,
                PolicyEvent::FocusHolderLost { .. }
                    | PolicyEvent::ViewDestroyed { .. }
                    | PolicyEvent::SessionClosed { .. }
            );
            if is_shell_exit {
                for decision in &mut out[start..] {
                    if matches!(decision, PolicyDecision::SetFocus { view: Some(_) }) {
                        *decision = PolicyDecision::SetFocus { view: None };
                    }
                }
            }
        }
    }

    let (mut core, _app1, _app2, shell) =
        shell_overlay_and_bar_setup_with_policy(ClearFocusOnShellExitPolicy {
            inner: FullscreenPolicy::new(800, 480).with_trusted_reserved_height(24),
        });
    // Create a second overlay (view 5: surf oid 9, obj oid 10) for the session-close check.
    send_call_ok(
        &mut core,
        shell,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(9),
            version: 2,
        },
        0,
        0,
    );
    send_call_ok(
        &mut core,
        shell,
        oid(4),
        Request::Shell(ShellRequest::CreateShellSurface {
            queued_before: 0,
            new_id: oid(10),
            version: 2,
            surface: oid(9),
            role: ShellSurfaceRole::Overlay,
        }),
        0,
        0,
    );

    // Hide path (FocusHolderLost -> explicit SetFocus { view: None }).
    assert_eq!(
        focus_shell_view(&mut core, shell, 3),
        Some(Event::Reply {
            status: ReplyStatus::Ok,
            detail: 0,
        })
    );
    send_call_ok(
        &mut core,
        shell,
        oid(6),
        Request::Shell(ShellRequest::SetVisible {
            queued_before: 0,
            visible: false,
        }),
        0,
        0,
    );
    assert_eq!(
        core.focus_holder(),
        None,
        "hide path must respect explicit policy SetFocus(None)"
    );

    // Destroy path (ViewDestroyed + FocusHolderLost -> explicit SetFocus { view: None }).
    send_call_ok(
        &mut core,
        shell,
        oid(6),
        Request::Shell(ShellRequest::SetVisible {
            queued_before: 0,
            visible: true,
        }),
        0,
        0,
    );
    assert_eq!(
        focus_shell_view(&mut core, shell, 3),
        Some(Event::Reply {
            status: ReplyStatus::Ok,
            detail: 0,
        })
    );
    send_queued(
        &mut core,
        shell,
        oid(6),
        Request::Shell(ShellRequest::DestroySurface),
    );
    assert_eq!(
        core.focus_holder(),
        None,
        "destroy path must respect explicit policy SetFocus(None)"
    );

    // Session-close path (SessionClosed -> explicit SetFocus { view: None }).
    assert_eq!(
        send_raw_request(
            &mut core,
            shell,
            oid(4),
            Request::Shell(ShellRequest::FocusView {
                queued_before: 1,
                view_id: 5,
            }),
        ),
        Some(Event::Reply {
            status: ReplyStatus::Ok,
            detail: 0,
        })
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(5)));
    core.close_session(shell);
    assert_eq!(
        core.focus_holder(),
        None,
        "session-close path must respect explicit policy SetFocus(None)"
    );
}

#[test]
fn status_bar_height_resize_repositions_running_app_views_without_overlap() {
    let reserved_top = 24;
    let (mut core, app1, _app2, shell) = v2_server_with_reserved(reserved_top);

    // Create a running AppView (view 1) and a StatusBar (view 2).
    send_call_ok(
        &mut core,
        app1,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(2),
            version: 2,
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
            version: 2,
            surface: oid(2),
        },
        0,
        0,
    );
    send_call_ok(
        &mut core,
        shell,
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: InterfaceId::ShellManager.number(),
            version: 2,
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
            version: 2,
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
            version: 2,
            surface: oid(3),
            role: ShellSurfaceRole::StatusBar,
        }),
        0,
        0,
    );

    let app_vk = kosmo_scene::ViewKey::new(1);
    let bar_vk = kosmo_scene::ViewKey::new(2);
    let initial_bar = core.scene().view(bar_vk).unwrap().placement.unwrap().rect;
    let initial_app = core.scene().view(app_vk).unwrap().placement.unwrap().rect;
    assert_eq!(initial_bar, Rect::new(0, reserved_top, 800, 24));
    assert_eq!(
        initial_app,
        Rect::new(0, reserved_top + 24, 800, 480 - reserved_top - 24)
    );

    // Resize the full-width StatusBar from height 24 to 39.
    send_call_ok(
        &mut core,
        shell,
        oid(4),
        Request::Shell(ShellRequest::SetPlacementV2 {
            queued_before: 0,
            layer: ShellLayer::Shell,
            x: 0,
            y: reserved_top,
            width: 800,
            height: 39,
            output_id: 0,
        }),
        0,
        0,
    );

    let resized_bar = core.scene().view(bar_vk).unwrap().placement.unwrap().rect;
    let resized_app = core.scene().view(app_vk).unwrap().placement.unwrap().rect;
    assert_eq!(resized_bar, Rect::new(0, reserved_top, 800, 39));
    assert!(
        resized_app.y >= resized_bar.y + 39,
        "running app view must sit below the resized status bar with zero overlap: bar={resized_bar:?} app={resized_app:?}"
    );
    assert_eq!(
        resized_app,
        Rect::new(0, reserved_top + 39, 800, 480 - reserved_top - 39)
    );
}

#[test]
fn shell_overlay_deferred_view_to_status_bar_hide_and_destroy_keeps_foreground_aligned() {
    let (mut core, app1, app2, shell) = shell_overlay_and_bar_setup();
    assert_eq!(
        focus_shell_view(&mut core, shell, 3),
        Some(Event::Reply {
            status: ReplyStatus::Ok,
            detail: 0,
        })
    );
    // app2 creates a background view (view 5) while the overlay holds focus; it becomes the opener.
    send_call_ok(
        &mut core,
        app2,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(6),
            version: 2,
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
            new_id: oid(7),
            version: 2,
            surface: oid(6),
        },
        0,
        0,
    );
    let rej0 = core.policy_rejections();

    // Transfer focus from the overlay directly to the status bar (view 4), then hide the bar.
    assert_eq!(
        focus_shell_view(&mut core, shell, 4),
        Some(Event::Reply {
            status: ReplyStatus::Ok,
            detail: 0,
        })
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(4)));
    assert_eq!(core.focus().foreground().map(|s| s.get()), Some(app2.0));

    send_call_ok(
        &mut core,
        shell,
        oid(8),
        Request::Shell(ShellRequest::SetVisible {
            queued_before: 0,
            visible: false,
        }),
        0,
        0,
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(5)));
    assert_eq!(core.focus().foreground().map(|s| s.get()), Some(app2.0));

    // Destroying app2's view 5 must move both keyboard focus and trusted foreground back to app1.
    send_queued(&mut core, app2, oid(7), Request::AppViewDestroy);
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(1)));
    assert_eq!(
        core.focus().foreground().map(|s| s.get()),
        Some(app1.0),
        "server foreground must follow the keyboard holder back to app1"
    );
    assert_eq!(core.policy_rejections(), rej0);
}

#[test]
fn shell_overlay_deferred_view_with_background_dialog_bar_hide_allows_holder_popup() {
    let (mut core, app1, app2, shell) = shell_overlay_and_bar_setup();
    assert_eq!(
        focus_shell_view(&mut core, shell, 3),
        Some(Event::Reply {
            status: ReplyStatus::Ok,
            detail: 0,
        })
    );
    // app2 creates deferred view 5 (saved as opener), then app1 opens a background modeless dialog
    // (view 6) on top of the Application stacking order.
    send_call_ok(
        &mut core,
        app2,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(6),
            version: 2,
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
            new_id: oid(7),
            version: 2,
            surface: oid(6),
        },
        0,
        0,
    );
    send_call_ok(
        &mut core,
        app1,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(6),
            version: 2,
        },
        0,
        0,
    );
    send_call_ok(
        &mut core,
        app1,
        ObjectId::SESSION,
        Request::CreateDialog {
            queued_before: 0,
            new_id: oid(7),
            version: 2,
            surface: oid(6),
            parent: oid(5).get(),
            modal: false,
        },
        0,
        0,
    );
    let rej0 = core.policy_rejections();

    assert_eq!(
        focus_shell_view(&mut core, shell, 4),
        Some(Event::Reply {
            status: ReplyStatus::Ok,
            detail: 0,
        })
    );
    send_call_ok(
        &mut core,
        shell,
        oid(8),
        Request::Shell(ShellRequest::SetVisible {
            queued_before: 0,
            visible: false,
        }),
        0,
        0,
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(5)));
    assert_eq!(core.focus().foreground().map(|s| s.get()), Some(app2.0));

    // The keyboard holder (app2 view 5) must match policy focus and be allowed to open a popup.
    send_call_ok(
        &mut core,
        app2,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(8),
            version: 2,
        },
        0,
        0,
    );
    let reply = send_raw_request(
        &mut core,
        app2,
        ObjectId::SESSION,
        Request::CreatePopup {
            queued_before: 0,
            new_id: oid(9),
            version: 1,
            surface: oid(8),
            parent: oid(6),
            anchor_x: 10,
            anchor_y: 10,
            anchor_width: 20,
            anchor_height: 20,
            width: 80,
            height: 40,
        },
    );
    assert_eq!(
        reply,
        Some(Event::Reply {
            status: ReplyStatus::Ok,
            detail: 0,
        }),
        "app holding server keyboard focus must be able to open a popup"
    );
    assert_eq!(core.policy_rejections(), rej0);
}

#[test]
fn shell_overlay_background_dialog_bar_hide_then_destroy_dialog_preserves_app_focus() {
    let (mut core, app1, _app2, shell) = shell_overlay_and_bar_setup();
    assert_eq!(
        focus_shell_view(&mut core, shell, 3),
        Some(Event::Reply {
            status: ReplyStatus::Ok,
            detail: 0,
        })
    );
    send_call_ok(
        &mut core,
        app1,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(6),
            version: 2,
        },
        0,
        0,
    );
    send_call_ok(
        &mut core,
        app1,
        ObjectId::SESSION,
        Request::CreateDialog {
            queued_before: 0,
            new_id: oid(7),
            version: 2,
            surface: oid(6),
            parent: oid(5).get(),
            modal: false,
        },
        0,
        0,
    );
    let rej0 = core.policy_rejections();

    assert_eq!(
        focus_shell_view(&mut core, shell, 4),
        Some(Event::Reply {
            status: ReplyStatus::Ok,
            detail: 0,
        })
    );
    send_call_ok(
        &mut core,
        shell,
        oid(8),
        Request::Shell(ShellRequest::SetVisible {
            queued_before: 0,
            visible: false,
        }),
        0,
        0,
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(1)));
    let order = core
        .scene()
        .stacking_order(OutputKey::new(0), Layer::Application)
        .unwrap();
    let pos = |k: u64| {
        order
            .iter()
            .position(|v| *v == kosmo_scene::ViewKey::new(k))
    };
    assert!(
        pos(5) > pos(1),
        "modeless dialog (view 5) must stay above its parent app (view 1): pos5={:?}, pos1={:?}",
        pos(5),
        pos(1)
    );

    // Destroying the background modeless dialog must keep keyboard focus on app1 (view 1).
    send_queued(&mut core, app1, oid(7), Request::AppViewDestroy);
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(1)));
    assert_eq!(core.focus().foreground().map(|s| s.get()), Some(app1.0));
    assert_eq!(core.policy_rejections(), rej0);
}

#[test]
fn status_bar_height_resize_keeps_unfocused_shell_overlay_above_app_popup() {
    let (mut core, app1, _app2, shell) = shell_overlay_and_bar_setup();
    let out = OutputKey::new(0);

    // Create an app popup anchored at the top edge of app1 so that resizing the status bar
    // from 24 to 39 shifts app1 downward and re-places the popup on Layer::Overlay.
    send_call_ok(
        &mut core,
        app1,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(6),
            version: 2,
        },
        0,
        0,
    );
    send_call_ok(
        &mut core,
        app1,
        ObjectId::SESSION,
        Request::CreatePopup {
            queued_before: 0,
            new_id: oid(7),
            version: 1,
            surface: oid(6),
            parent: oid(4),
            anchor_x: 0,
            anchor_y: 0,
            anchor_width: 10,
            anchor_height: 10,
            width: 40,
            height: 20,
        },
        0,
        0,
    );

    let before = core
        .scene()
        .stacking_order(out, Layer::Overlay)
        .unwrap()
        .to_vec();
    let overlay_vk = kosmo_scene::ViewKey::new(3);
    let popup_vk = kosmo_scene::ViewKey::new(5);
    assert!(
        before.iter().position(|v| *v == overlay_vk) > before.iter().position(|v| *v == popup_vk),
        "unfocused shell overlay must start above app popup: {before:?}"
    );

    let rej0 = core.policy_rejections();
    send_call_ok(
        &mut core,
        shell,
        oid(8),
        Request::Shell(ShellRequest::SetPlacementV2 {
            queued_before: 0,
            layer: ShellLayer::Shell,
            x: 0,
            y: 24,
            width: 800,
            height: 39,
            output_id: 0,
        }),
        0,
        0,
    );

    let after = core
        .scene()
        .stacking_order(out, Layer::Overlay)
        .unwrap()
        .to_vec();
    assert!(
        after.iter().position(|v| *v == overlay_vk) > after.iter().position(|v| *v == popup_vk),
        "unfocused shell overlay must remain above app popup after status-bar resize: {after:?}"
    );
    let app_rect = core
        .scene()
        .view(kosmo_scene::ViewKey::new(1))
        .unwrap()
        .placement
        .unwrap()
        .rect;
    assert_eq!(app_rect, Rect::new(0, 24 + 39, 800, 480 - 24 - 39));
    assert_eq!(core.policy_rejections(), rej0);
}

#[test]
fn status_bar_offset_y_placement_does_not_reflow_app_views() {
    let reserved_top = 24;
    let (mut core, app1, _app2, shell) = v2_server_with_reserved(reserved_top);

    send_call_ok(
        &mut core,
        app1,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(2),
            version: 2,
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
            version: 2,
            surface: oid(2),
        },
        0,
        0,
    );
    send_call_ok(
        &mut core,
        shell,
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: InterfaceId::ShellManager.number(),
            version: 2,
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
            version: 2,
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
            version: 2,
            surface: oid(3),
            role: ShellSurfaceRole::StatusBar,
        }),
        0,
        0,
    );

    let app_vk = kosmo_scene::ViewKey::new(1);
    let expected_initial = Rect::new(0, reserved_top + 24, 800, 480 - reserved_top - 24);
    assert_eq!(
        core.scene().view(app_vk).unwrap().placement.unwrap().rect,
        expected_initial
    );

    // A full-width status bar placed away from the reserved-strip bottom (y=100 != 24)
    // must not trigger status-bar height reflow of running app views.
    send_call_ok(
        &mut core,
        shell,
        oid(4),
        Request::Shell(ShellRequest::SetPlacementV2 {
            queued_before: 0,
            layer: ShellLayer::Shell,
            x: 0,
            y: 100,
            width: 800,
            height: 39,
            output_id: 0,
        }),
        0,
        0,
    );
    assert_eq!(
        core.scene().view(app_vk).unwrap().placement.unwrap().rect,
        expected_initial,
        "offset-y status bar placement must not reflow application views"
    );
}

#[test]
fn status_bar_partial_width_then_full_width_same_height_reflows_app_views() {
    let reserved_top = 24;
    let (mut core, app1, _app2, shell) = v2_server_with_reserved(reserved_top);

    send_call_ok(
        &mut core,
        app1,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(2),
            version: 2,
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
            version: 2,
            surface: oid(2),
        },
        0,
        0,
    );
    send_call_ok(
        &mut core,
        shell,
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: InterfaceId::ShellManager.number(),
            version: 2,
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
            version: 2,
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
            version: 2,
            surface: oid(3),
            role: ShellSurfaceRole::StatusBar,
        }),
        0,
        0,
    );

    let app_vk = kosmo_scene::ViewKey::new(1);
    let bar_vk = kosmo_scene::ViewKey::new(2);
    let expected_initial = Rect::new(0, reserved_top + 24, 800, 480 - reserved_top - 24);
    let rej0 = core.policy_rejections();

    // First resize while partial-width (x=10, width=790): must not reflow app views.
    send_call_ok(
        &mut core,
        shell,
        oid(4),
        Request::Shell(ShellRequest::SetPlacementV2 {
            queued_before: 0,
            layer: ShellLayer::Shell,
            x: 10,
            y: reserved_top,
            width: 790,
            height: 39,
            output_id: 0,
        }),
        0,
        0,
    );
    assert_eq!(
        core.scene().view(app_vk).unwrap().placement.unwrap().rect,
        expected_initial,
        "partial-width status bar resize must not reflow application views"
    );

    // Then expand to full-width at the same height (39): must reflow app views below the bar.
    send_call_ok(
        &mut core,
        shell,
        oid(4),
        Request::Shell(ShellRequest::SetPlacementV2 {
            queued_before: 0,
            layer: ShellLayer::Shell,
            x: 0,
            y: reserved_top,
            width: 800,
            height: 39,
            output_id: 0,
        }),
        0,
        0,
    );
    let bar_rect = core.scene().view(bar_vk).unwrap().placement.unwrap().rect;
    let app_rect = core.scene().view(app_vk).unwrap().placement.unwrap().rect;
    assert_eq!(bar_rect, Rect::new(0, reserved_top, 800, 39));
    assert_eq!(
        app_rect,
        Rect::new(0, reserved_top + 39, 800, 480 - reserved_top - 39)
    );
    assert!(!bar_rect.intersects(app_rect));
    assert_eq!(core.policy_rejections(), rej0);
}

#[test]
fn background_standalone_dialog_during_shell_overlay_focuses_on_overlay_close() {
    let (mut core, _app1, app2, shell) = shell_overlay_and_bar_setup();
    assert_eq!(
        focus_shell_view(&mut core, shell, 3),
        Some(Event::Reply {
            status: ReplyStatus::Ok,
            detail: 0,
        })
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(3)));

    // app2 creates a parentless standalone dialog (view 5) while the shell overlay holds focus.
    send_call_ok(
        &mut core,
        app2,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(6),
            version: 2,
        },
        0,
        0,
    );
    send_call_ok(
        &mut core,
        app2,
        ObjectId::SESSION,
        Request::CreateDialog {
            queued_before: 0,
            new_id: oid(7),
            version: 2,
            surface: oid(6),
            parent: 0,
            modal: false,
        },
        0,
        0,
    );
    assert_eq!(
        core.focus_holder(),
        Some(kosmo_focus::ViewKey::new(3)),
        "standalone dialog must not steal focus from the active shell overlay"
    );

    // Closing the overlay must focus and raise the deferred standalone dialog above fullscreen apps.
    send_queued(
        &mut core,
        shell,
        oid(6),
        Request::Shell(ShellRequest::DestroySurface),
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(5)));
    assert_eq!(core.focus().foreground().map(|s| s.get()), Some(app2.0));
    let order = core
        .scene()
        .stacking_order(OutputKey::new(0), Layer::Application)
        .unwrap();
    let pos = |k: u64| {
        order
            .iter()
            .position(|v| *v == kosmo_scene::ViewKey::new(k))
    };
    assert!(
        pos(5) > pos(1),
        "standalone dialog (view 5) must be raised above fullscreen app1 (view 1): pos5={:?}, pos1={:?}",
        pos(5),
        pos(1)
    );
}

#[test]
fn policy_set_focus_none_clears_pre_shell_focus_before_shell_destroy_fallback() {
    struct ClearFocusAndSilentBarExitPolicy {
        inner: FullscreenPolicy,
    }
    impl WindowPolicy for ClearFocusAndSilentBarExitPolicy {
        fn handle(&mut self, event: PolicyEvent, out: &mut Vec<PolicyDecision>) {
            let start = out.len();
            self.inner.handle(event, out);
            match event {
                PolicyEvent::ShellActivateView {
                    view: PolicyViewId(2),
                } => {
                    for d in &mut out[start..] {
                        if matches!(d, PolicyDecision::SetFocus { view: Some(_) }) {
                            *d = PolicyDecision::SetFocus { view: None };
                        }
                    }
                }
                PolicyEvent::FocusHolderLost {
                    previous: PolicyViewId(4),
                } => {
                    out.truncate(start);
                }
                _ => {}
            }
        }
    }

    let (mut core, _app1, _app2, shell) =
        shell_overlay_and_bar_setup_with_policy(ClearFocusAndSilentBarExitPolicy {
            inner: FullscreenPolicy::new(800, 480).with_trusted_reserved_height(24),
        });
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(1)));

    // Focusing the status bar (view 4) from app1 (view 1) records pre_shell_focus = Some(1).
    assert_eq!(
        focus_shell_view(&mut core, shell, 4),
        Some(Event::Reply {
            status: ReplyStatus::Ok,
            detail: 0,
        })
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(4)));

    // Activating app2 (view 2) raises view 2 to the top of Layer::Application and emits
    // PolicyDecision::SetFocus { view: None }, which must clear both focus holder and
    // pre_shell_focus.
    send_call_ok(
        &mut core,
        shell,
        oid(4),
        Request::Shell(ShellRequest::ActivateView {
            queued_before: 0,
            view_id: 2,
        }),
        0,
        0,
    );
    assert_eq!(core.focus_holder(), None);

    // Refocus the status bar while no view holds focus (so pre_shell_focus is not overwritten),
    // then destroy the bar with policy emitting no SetFocus. Server fallback must pick the top
    // of the Application stacking order (view 2), never a stale pre_shell_focus (view 1).
    assert_eq!(
        focus_shell_view(&mut core, shell, 4),
        Some(Event::Reply {
            status: ReplyStatus::Ok,
            detail: 0,
        })
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(4)));

    send_queued(
        &mut core,
        shell,
        oid(8),
        Request::Shell(ShellRequest::DestroySurface),
    );
    assert_eq!(
        core.focus_holder(),
        Some(kosmo_focus::ViewKey::new(2)),
        "clearing focus via PolicyDecision::SetFocus(None) must clear stale pre_shell_focus"
    );
}

fn send_call_ok_detail<P: WindowPolicy>(
    core: &mut ServerCore<P>,
    sess: ServerSessionId,
    target: ObjectId,
    req: Request,
) -> u32 {
    let frame = encode_req(target, req);
    let step = core.send_request(sess, &frame, 0, 0);
    assert!(!step.closed, "unexpected session close on call");
    match decode_session_evt(&step.reply.expect("Reply")) {
        Event::Reply {
            status: ReplyStatus::Ok,
            detail,
        } => detail,
        other => panic!("expected Reply::Ok, got {other:?}"),
    }
}

fn pop_all_events<P: WindowPolicy>(
    core: &mut ServerCore<P>,
    sess: ServerSessionId,
) -> Vec<(ObjectId, Event)> {
    let mut out = Vec::new();
    while let Some(raw) = core.pop_event(sess) {
        let table = *core.session(sess).unwrap().object_table();
        if let Ok(decoded) = decode_event(&raw, &table) {
            out.push((decoded.object, decoded.event));
        }
    }
    out
}

#[test]
fn output_bind_snapshot_broadcast_destroy_and_capacity_limit_bounds() {
    let mut cfg = ServerConfig::v0_v2(Epoch::new(1));
    cfg.output_width = 480;
    cfg.output_height = 200;
    let pt = PolicyTable::new(cfg.quotas)
        .with_peer(PeerId(3), SessionRole::SHELL, None)
        .with_peer(PeerId(4), SessionRole::APPLICATION, None);
    let out_cfg = OutputConfig::new(Size::new(480, 200), Some(Rect::new(0, 0, 480, 24)));
    let mut core = ServerCore::new_with_output_configs(
        cfg,
        &[out_cfg],
        8,
        &[],
        pt,
        FullscreenPolicy::new(480, 200).with_trusted_reserved_height(24),
    )
    .unwrap();

    let shell = core.open_session(PeerId(3)).unwrap();
    let _ = establish_version(&mut core, shell, 2);
    let app = core.open_session(PeerId(4)).unwrap();
    let _ = establish_version(&mut core, app, 2);

    // Shell binds ShellManager v2 (id=2) and Output v1 (id=3).
    send_call_ok(
        &mut core,
        shell,
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: InterfaceId::ShellManager.number(),
            new_id: oid(2),
            version: 2,
        },
        0,
        0,
    );
    send_call_ok(
        &mut core,
        shell,
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: InterfaceId::Output.number(),
            new_id: oid(3),
            version: 1,
        },
        0,
        0,
    );
    // App binds two independent Output handles (multi-instance allowed, id=2 and id=3).
    send_call_ok(
        &mut core,
        app,
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: InterfaceId::Output.number(),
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
        Request::Bind {
            queued_before: 0,
            interface: InterfaceId::Output.number(),
            new_id: oid(3),
            version: 1,
        },
        0,
        0,
    );

    // Initial bind snapshot delivers OutputGeometry + OutputModeChanged + OutputDone for output 0.
    let app_snap = pop_all_events(&mut core, app);
    let obj2_snap: Vec<Event> = app_snap
        .iter()
        .filter(|(obj, _)| *obj == oid(2))
        .map(|(_, ev)| *ev)
        .collect();
    assert_eq!(obj2_snap.len(), 3);
    assert!(matches!(
        obj2_snap[0],
        Event::OutputGeometry {
            output_id: 0,
            logical_width: 480,
            logical_height: 200,
            transform: OutputTransform::Normal,
            scale_num: 1,
            scale_den: 1,
            ..
        }
    ));
    assert!(matches!(
        obj2_snap[1],
        Event::OutputModeChanged {
            output_id: 0,
            logical_width: 480,
            logical_height: 200,
            ..
        }
    ));
    assert_eq!(obj2_snap[2], Event::OutputDone { output_id: 0 });
    let _ = pop_all_events(&mut core, shell);

    // Destroy app's second Output handle (id=3) -> unsubscribed; subsequent request fails with UnknownObject.
    send_queued(&mut core, app, oid(3), Request::OutputDestroy);

    // Parameter bounds: downscaling (num < den), >4x scale, logical/physical BufferDesc overflow,
    // and MIN_RESERVED_WIDTH / MIN_RESERVED_HEIGHT / empty-safe-area violations return InvalidArgument.
    for (w, h, sn, sd) in [
        (320_u32, 200_u32, 1_u32, 2_u32),
        (320, 200, 5, 1),
        (16_384, 16_384, 1, 1),
        (8_192, 100, 2, 1),
        (4_096, 4_096, 2, 1),
        (16, 64, 1, 1),
        (64, 8, 1, 1),
        (64, 1, 1, 1),
    ] {
        send_call_err(
            &mut core,
            shell,
            oid(2),
            Request::Shell(ShellRequest::AddLogicalOutput {
                queued_before: 0,
                x: 480,
                y: 0,
                width: w,
                height: h,
                transform: OutputTransform::Normal,
                scale_num: sn,
                scale_den: sd,
            }),
            0,
            0,
            CallError::InvalidArgument,
            0,
        );
    }
    assert_eq!(core.logical_outputs().len(), 1);
    assert!(pop_all_events(&mut core, app).is_empty());

    // At-limit: add 3 logical outputs (ids 1, 2, 3) reaching MAX_OUTPUTS = 4.
    for (idx, (w, h, tr, sn, sd)) in [
        (320_u32, 240_u32, OutputTransform::Rotate90, 3_u32, 2_u32),
        (640, 480, OutputTransform::Rotate180, 2, 1),
        (400, 300, OutputTransform::Rotate270, 1, 1),
    ]
    .into_iter()
    .enumerate()
    {
        let assigned = send_call_ok_detail(
            &mut core,
            shell,
            oid(2),
            Request::Shell(ShellRequest::AddLogicalOutput {
                queued_before: 0,
                x: (idx as u32 + 1) * 480,
                y: 0,
                width: w,
                height: h,
                transform: tr,
                scale_num: sn,
                scale_den: sd,
            }),
        );
        assert_eq!(assigned, (idx as u32) + 1);
    }
    assert_eq!(core.logical_outputs().len(), kosmo_server::MAX_OUTPUTS);
    assert_eq!(core.scene().output_count(), kosmo_server::MAX_OUTPUTS);
    for id in 0..4_u64 {
        assert!(
            core.indicator()
                .output_rect(kosmo_indicator::OutputKey::new(id))
                .is_some(),
            "output {id} must have reserved indicator rect"
        );
    }

    // Subscribed live Output object (id=2) received all 3 broadcasts; destroyed id=3 received 0.
    let app_evts = pop_all_events(&mut core, app);
    assert_eq!(app_evts.iter().filter(|(obj, _)| *obj == oid(3)).count(), 0);
    assert_eq!(app_evts.iter().filter(|(obj, _)| *obj == oid(2)).count(), 9);
    let _ = pop_all_events(&mut core, shell);

    // Over-limit: 5th AddLogicalOutput returns CallError::QuotaExceeded(detail=InterfaceId::Output=14) with zero mutation.
    send_call_err(
        &mut core,
        shell,
        oid(2),
        Request::Shell(ShellRequest::AddLogicalOutput {
            queued_before: 0,
            x: 2000,
            y: 0,
            width: 320,
            height: 200,
            transform: OutputTransform::Normal,
            scale_num: 1,
            scale_den: 1,
        }),
        0,
        0,
        CallError::QuotaExceeded,
        u32::from(InterfaceId::Output.number()),
    );
    assert_eq!(core.logical_outputs().len(), kosmo_server::MAX_OUTPUTS);
    assert!(
        pop_all_events(&mut core, app).is_empty(),
        "over-limit rejection must not broadcast Output events"
    );

    // Unknown output removal returns InvalidArgument with zero mutation.
    send_call_err(
        &mut core,
        shell,
        oid(2),
        Request::Shell(ShellRequest::RemoveLogicalOutput {
            queued_before: 0,
            output_id: 99,
        }),
        0,
        0,
        CallError::InvalidArgument,
        0,
    );
    assert_eq!(core.logical_outputs().len(), kosmo_server::MAX_OUTPUTS);

    // Remove output 3 -> broadcasts OutputRemoved + OutputDone and frees capacity.
    send_call_ok(
        &mut core,
        shell,
        oid(2),
        Request::Shell(ShellRequest::RemoveLogicalOutput {
            queued_before: 0,
            output_id: 3,
        }),
        0,
        0,
    );
    assert_eq!(core.logical_outputs().len(), 3);
    let rem_evts = pop_all_events(&mut core, app);
    assert_eq!(
        rem_evts,
        vec![
            (oid(2), Event::OutputRemoved { output_id: 3 }),
            (oid(2), Event::OutputDone { output_id: 3 }),
        ]
    );

    // Re-add after removal gets strictly monotonic ID 4 (never reusing removed ID 3).
    let readded_id = send_call_ok_detail(
        &mut core,
        shell,
        oid(2),
        Request::Shell(ShellRequest::AddLogicalOutput {
            queued_before: 0,
            x: 1920,
            y: 0,
            width: 320,
            height: 200,
            transform: OutputTransform::Normal,
            scale_num: 1,
            scale_den: 1,
        }),
    );
    assert_eq!(readded_id, 4);
    assert_eq!(core.logical_outputs().len(), kosmo_server::MAX_OUTPUTS);

    // Post-destroy request on destroyed Output handle (id=3) triggers UnknownObject(68).
    send_expect_violation(
        &mut core,
        app,
        &encode_req(oid(3), Request::OutputDestroy),
        ViolationReason::UnknownObject,
        "OutputDestroy on destroyed Output handle",
    );

    // Removing primary output_id=0 triggers protocol OutOfRange(66) violation on shell.
    let zero_out_remove = raw_wire_frame(oid(2).get(), 6, &[0, 0, 0]);
    send_expect_violation(
        &mut core,
        shell,
        &zero_out_remove,
        ViolationReason::OutOfRange,
        "RemoveLogicalOutput output_id == 0",
    );
    assert!(core.logical_outputs().contains_key(&0));
}

#[test]
fn logical_output_migration_preserves_focus_clamps_safe_area_and_enforces_shell_privilege() {
    let mut cfg = ServerConfig::v0_v2(Epoch::new(1));
    cfg.output_width = 320;
    cfg.output_height = 200;
    let pt = PolicyTable::new(cfg.quotas)
        .with_peer(PeerId(3), SessionRole::SHELL, None)
        .with_peer(PeerId(4), SessionRole::APPLICATION, None)
        .with_peer(PeerId(5), SessionRole::APPLICATION, None);
    let out_cfg = OutputConfig::new(Size::new(320, 200), Some(Rect::new(0, 0, 320, 24)));
    let mut core = ServerCore::new_with_output_configs(
        cfg,
        &[out_cfg],
        8,
        &[],
        pt,
        FullscreenPolicy::new(320, 200).with_trusted_reserved_height(24),
    )
    .unwrap();

    let shell = core.open_session(PeerId(3)).unwrap();
    let _ = establish_version(&mut core, shell, 2);
    let app_a = core.open_session(PeerId(4)).unwrap();
    let _ = establish_version(&mut core, app_a, 2);
    let app_b = core.open_session(PeerId(5)).unwrap();
    let _ = establish_version(&mut core, app_b, 2);

    // Non-shell app_a cannot bind ShellManager or mutate outputs (negative privilege check).
    send_call_err(
        &mut core,
        app_a,
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: InterfaceId::ShellManager.number(),
            new_id: oid(2),
            version: 2,
        },
        0,
        0,
        CallError::PermissionDenied,
        u32::from(InterfaceId::ShellManager.number()),
    );
    assert_eq!(core.logical_outputs().len(), 1);

    // Shell binds ShellManager v2 (id=2).
    send_call_ok(
        &mut core,
        shell,
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: InterfaceId::ShellManager.number(),
            new_id: oid(2),
            version: 2,
        },
        0,
        0,
    );
    // app_a binds Output (id=3) to watch output changes.
    send_call_ok(
        &mut core,
        app_a,
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: InterfaceId::Output.number(),
            new_id: oid(3),
            version: 1,
        },
        0,
        0,
    );
    let _ = pop_all_events(&mut core, app_a);

    // Create app_a view (view_key 1) on primary output 0.
    send_call_ok(
        &mut core,
        app_a,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(4),
            version: 2,
        },
        0,
        0,
    );
    send_call_ok(
        &mut core,
        app_a,
        ObjectId::SESSION,
        Request::CreateAppView {
            queued_before: 0,
            new_id: oid(5),
            version: 2,
            surface: oid(4),
        },
        0,
        0,
    );
    let gen_before_add = core.focus_generation();
    let holder_before_add = core.focus_holder();
    assert_eq!(holder_before_add, Some(kosmo_focus::ViewKey::new(1)));

    // Add larger secondary output 1 (800x480) -> primary app_a focus & FocusGen untouched.
    let out1 = send_call_ok_detail(
        &mut core,
        shell,
        oid(2),
        Request::Shell(ShellRequest::AddLogicalOutput {
            queued_before: 0,
            x: 320,
            y: 0,
            width: 800,
            height: 480,
            transform: OutputTransform::Normal,
            scale_num: 1,
            scale_den: 1,
        }),
    );
    assert_eq!(out1, 1);
    assert_eq!(core.focus_generation(), gen_before_add);
    assert_eq!(core.focus_holder(), holder_before_add);

    // Create app_b view (view_key 2) and assign it onto output 1, plus popup (view_key 3) on output 1.
    send_call_ok(
        &mut core,
        app_b,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(2),
            version: 2,
        },
        0,
        0,
    );
    send_call_ok(
        &mut core,
        app_b,
        ObjectId::SESSION,
        Request::CreateAppView {
            queued_before: 0,
            new_id: oid(3),
            version: 2,
            surface: oid(2),
        },
        0,
        0,
    );
    assert!(core.assign_view_output(2, 1));
    let b_on_1 = core
        .scene()
        .view(kosmo_scene::ViewKey::new(2))
        .unwrap()
        .placement
        .unwrap();
    assert_eq!(b_on_1.output, OutputKey::new(1));
    assert_eq!(b_on_1.rect.width, 800);

    // Open a popup anchored to focused app_b on output 1.
    send_call_ok(
        &mut core,
        app_b,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(4),
            version: 2,
        },
        0,
        0,
    );
    send_call_ok(
        &mut core,
        app_b,
        ObjectId::SESSION,
        Request::CreatePopup {
            queued_before: 0,
            new_id: oid(5),
            version: 1,
            surface: oid(4),
            parent: oid(2),
            anchor_x: 10,
            anchor_y: 10,
            anchor_width: 20,
            anchor_height: 16,
            width: 100,
            height: 60,
        },
        0,
        0,
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(3)));
    let gen_with_popup = core.focus_generation();
    let _ = pop_all_events(&mut core, app_b);

    // Remove output 1 -> popup dismissed (PopupDismissed), focus restored to app_b with bumped FocusGen,
    // app_b migrated and clamped strictly below output 0 reserved strip (y >= 24, 320x176),
    // and AppViewConfigureV2 sent for the clamped size!
    send_call_ok(
        &mut core,
        shell,
        oid(2),
        Request::Shell(ShellRequest::RemoveLogicalOutput {
            queued_before: 0,
            output_id: 1,
        }),
        0,
        0,
    );
    assert_eq!(core.logical_outputs().len(), 1);
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(2)));
    assert!(core.focus_generation() > gen_with_popup);
    assert_eq!(
        core.focus().foreground(),
        Some(kosmo_focus::SessionKey::new(app_b.0))
    );
    let b_migrated = core
        .scene()
        .view(kosmo_scene::ViewKey::new(2))
        .unwrap()
        .placement
        .unwrap();
    assert_eq!(b_migrated.output, OutputKey::new(0));
    assert!(b_migrated.rect.y >= 24);
    assert_eq!(b_migrated.rect.width, 320);
    assert_eq!(b_migrated.rect.height, 176);
    // Server-level Layer::Application z-order: focused migrated app_b (view 2) is stacked above app_a (view 1).
    let app_stack_after_rem = core
        .scene()
        .stacking_order(OutputKey::new(0), Layer::Application)
        .unwrap();
    let pos_a_after_rem = app_stack_after_rem
        .iter()
        .position(|&vk| vk == kosmo_scene::ViewKey::new(1))
        .expect("app_a on output 0");
    let pos_b_after_rem = app_stack_after_rem
        .iter()
        .position(|&vk| vk == kosmo_scene::ViewKey::new(2))
        .expect("app_b on output 0");
    assert!(
        pos_b_after_rem > pos_a_after_rem,
        "focused migrated app_b must be stacked above app_a on output 0 (pos_b={pos_b_after_rem}, pos_a={pos_a_after_rem})"
    );

    let b_evts = pop_all_events(&mut core, app_b);
    assert!(
        b_evts
            .iter()
            .any(|(obj, ev)| *obj == oid(5) && matches!(ev, Event::PopupDismissed)),
        "popup on removed output must receive PopupDismissed"
    );
    assert!(
        b_evts.iter().any(|(obj, ev)| *obj == oid(3)
            && matches!(
                ev,
                Event::AppViewConfigureV2 {
                    width: 320,
                    height: 176,
                    ..
                }
            )),
        "migrated app resized onto smaller destination must receive AppViewConfigureV2(320, 176)"
    );

    // Additional server-level migration cases:
    // 1. Background app on removed output does not steal focus from focused app on remaining output.
    // 2. Task-modal dialog + parent migrate together while preserving modal focus.
    // 3. ShellOverlay + Shell status bar migrate cleanly below reserved area and preserve overlay opener restore.
    // 4. Three outputs -> remove 1 -> remove 2 -> next AddLogicalOutput allocates monotonic ID.
    let out2 = send_call_ok_detail(
        &mut core,
        shell,
        oid(2),
        Request::Shell(ShellRequest::AddLogicalOutput {
            queued_before: 0,
            x: 320,
            y: 0,
            width: 640,
            height: 400,
            transform: OutputTransform::Normal,
            scale_num: 1,
            scale_den: 1,
        }),
    );
    assert_eq!(out2, 2);
    let out3 = send_call_ok_detail(
        &mut core,
        shell,
        oid(2),
        Request::Shell(ShellRequest::AddLogicalOutput {
            queued_before: 0,
            x: 960,
            y: 0,
            width: 640,
            height: 400,
            transform: OutputTransform::Normal,
            scale_num: 1,
            scale_den: 1,
        }),
    );
    assert_eq!(out3, 3);

    // Place app_a (background, view 1) onto out2 while app_b (view 2) holds focus on output 0.
    assert!(core.assign_view_output(1, out2));
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(2)));
    let gen_bg = core.focus_generation();
    send_call_ok(
        &mut core,
        shell,
        oid(2),
        Request::Shell(ShellRequest::RemoveLogicalOutput {
            queued_before: 0,
            output_id: out2,
        }),
        0,
        0,
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(2)));
    assert_eq!(core.focus_generation(), gen_bg);
    assert_eq!(
        core.scene()
            .view(kosmo_scene::ViewKey::new(1))
            .unwrap()
            .placement
            .unwrap()
            .output,
        OutputKey::new(0)
    );
    // Server-level Layer::Application z-order: focused app_b (view 2) remains stacked above migrated bg app_a (view 1).
    let app_stack_bg = core
        .scene()
        .stacking_order(OutputKey::new(0), Layer::Application)
        .unwrap();
    let pos_a = app_stack_bg
        .iter()
        .position(|&vk| vk == kosmo_scene::ViewKey::new(1))
        .expect("app_a on output 0");
    let pos_b = app_stack_bg
        .iter()
        .position(|&vk| vk == kosmo_scene::ViewKey::new(2))
        .expect("app_b on output 0");
    assert!(
        pos_b > pos_a,
        "focused app_b must remain stacked above migrated background app_a (pos_b={pos_b}, pos_a={pos_a})"
    );

    // Move app_b (view 2) + a task-modal dialog (view 4) + shell status bar (view 5) + shell overlay (view 6)
    // onto out3, focus the shell overlay BEFORE removing out3 so overlay focus + pre_shell_overlay_focus
    // survive removal intact.
    assert!(core.assign_view_output(2, out3));
    send_call_ok(
        &mut core,
        app_b,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(6),
            version: 2,
        },
        0,
        0,
    );
    send_call_ok(
        &mut core,
        app_b,
        ObjectId::SESSION,
        Request::CreateDialog {
            queued_before: 0,
            new_id: oid(7),
            version: 2,
            surface: oid(6),
            parent: oid(3).get(),
            modal: true,
        },
        0,
        0,
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(4)));

    // Shell creates StatusBar (surf=3, sh=4 -> view 5) and Overlay (surf=5, sh=6 -> view 6) on out3.
    for (s_id, sh_id, role, layer, y, h) in [
        (
            oid(3),
            oid(4),
            ShellSurfaceRole::StatusBar,
            ShellLayer::Shell,
            24,
            24,
        ),
        (
            oid(5),
            oid(6),
            ShellSurfaceRole::Overlay,
            ShellLayer::Overlay,
            60,
            200,
        ),
    ] {
        send_call_ok(
            &mut core,
            shell,
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 0,
                new_id: s_id,
                version: 2,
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
                new_id: sh_id,
                version: 2,
                surface: s_id,
                role,
            }),
            0,
            0,
        );
        send_call_ok(
            &mut core,
            shell,
            sh_id,
            Request::Shell(ShellRequest::SetPlacementV2 {
                queued_before: 0,
                layer,
                x: 0,
                y,
                width: 640,
                height: h,
                output_id: out3,
            }),
            0,
            0,
        );
    }

    // Focus the ShellOverlay (view 6) on out3 BEFORE removing out3 (opener is modal dialog view 4).
    send_call_ok(
        &mut core,
        shell,
        oid(2),
        Request::Shell(ShellRequest::FocusView {
            queued_before: 0,
            view_id: 6,
        }),
        0,
        0,
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(6)));

    send_call_ok(
        &mut core,
        shell,
        oid(2),
        Request::Shell(ShellRequest::RemoveLogicalOutput {
            queued_before: 0,
            output_id: out3,
        }),
        0,
        0,
    );
    // Parent + modal dialog + shell surfaces all migrated to output 0, preserving visibility,
    // layer, safe-area clamping, centered modal dialog geometry, and overlay focus!
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(6)));
    let visible_scene_views: Vec<kosmo_scene::ViewKey> = core
        .scene()
        .scene(OutputKey::new(0))
        .map(|p| p.view)
        .collect();
    for vk in [2_u64, 4, 5, 6] {
        let key = kosmo_scene::ViewKey::new(vk);
        assert!(
            visible_scene_views.contains(&key),
            "migrated view {vk} must remain visible in output 0 scene"
        );
        let pl = core.scene().view(key).unwrap().placement.unwrap();
        assert_eq!(pl.output, OutputKey::new(0));
        assert!(pl.rect.y >= 24, "view {vk} must stay below reserved strip");
        assert!(pl.rect.y + pl.rect.height <= 200);
        assert!(pl.rect.x + pl.rect.width <= 320);
    }
    // Verify modal dialog (view 4) is stacked above parent app_b (view 2) and centered in output 0's app area.
    let app_stack_after = core
        .scene()
        .stacking_order(OutputKey::new(0), Layer::Application)
        .unwrap();
    let pos_parent = app_stack_after
        .iter()
        .position(|&vk| vk == kosmo_scene::ViewKey::new(2))
        .expect("parent app_b on output 0");
    let pos_modal = app_stack_after
        .iter()
        .position(|&vk| vk == kosmo_scene::ViewKey::new(4))
        .expect("modal dialog on output 0");
    assert!(
        pos_modal > pos_parent,
        "task-modal dialog must stay stacked above its parent after migration (pos_modal={pos_modal}, pos_parent={pos_parent})"
    );
    let parent_rect = core
        .scene()
        .view(kosmo_scene::ViewKey::new(2))
        .unwrap()
        .placement
        .unwrap()
        .rect;
    let modal_rect = core
        .scene()
        .view(kosmo_scene::ViewKey::new(4))
        .unwrap()
        .placement
        .unwrap()
        .rect;
    assert_eq!(
        modal_rect.x,
        parent_rect.x + (parent_rect.width - modal_rect.width) / 2,
        "migrated modal dialog must be horizontally centered inside output 0 app area"
    );
    assert_eq!(
        modal_rect.y,
        parent_rect.y + (parent_rect.height - modal_rect.height) / 2,
        "migrated modal dialog must be vertically centered inside output 0 app area"
    );
    assert_eq!(
        core.scene()
            .view(kosmo_scene::ViewKey::new(5))
            .unwrap()
            .placement
            .unwrap()
            .layer,
        Layer::Shell
    );
    assert_eq!(
        core.scene()
            .view(kosmo_scene::ViewKey::new(6))
            .unwrap()
            .placement
            .unwrap()
            .layer,
        Layer::Overlay
    );

    // Destroy the migrated focused overlay (view 6) -> focus returns to opener (view 4) with strictly incremented FocusGen.
    let gen_before_overlay_close = core.focus_generation();
    send_queued(
        &mut core,
        shell,
        oid(6),
        Request::Shell(ShellRequest::DestroySurface),
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(4)));
    assert!(
        core.focus_generation() > gen_before_overlay_close,
        "closing migrated ShellOverlay must strictly increment FocusGen"
    );

    // Shell RemoveLogicalOutput against a device-backed secondary output (!is_virtual) fails with InvalidArgument.
    let dev_out = core
        .add_device_output(320, 200, 60_000)
        .expect("add secondary device output");
    assert_eq!(dev_out.output_id, 4);
    send_call_err(
        &mut core,
        shell,
        oid(2),
        Request::Shell(ShellRequest::RemoveLogicalOutput {
            queued_before: 1,
            output_id: dev_out.output_id,
        }),
        0,
        0,
        CallError::InvalidArgument,
        0,
    );
    assert!(core.logical_outputs().contains_key(&dev_out.output_id));
    assert!(core.remove_device_output(dev_out.output_id));

    // Monotonic ID check after removing out2, out3, and dev_out(4): next AddLogicalOutput gets ID 5.
    let out5 = send_call_ok_detail(
        &mut core,
        shell,
        oid(2),
        Request::Shell(ShellRequest::AddLogicalOutput {
            queued_before: 1,
            x: 320,
            y: 0,
            width: 320,
            height: 200,
            transform: OutputTransform::Normal,
            scale_num: 1,
            scale_den: 1,
        }),
    );
    assert_eq!(out5, 5);
    send_call_ok(
        &mut core,
        shell,
        oid(2),
        Request::Shell(ShellRequest::RemoveLogicalOutput {
            queued_before: 1,
            output_id: out5,
        }),
        0,
        0,
    );

    // Removing the last remaining output via device removal API is rejected cleanly.
    assert!(!core.remove_device_output(0));
    assert_eq!(core.logical_outputs().len(), 1);

    // Direct AddLogicalOutput and RemoveLogicalOutput frames sent by non-shell app sessions to
    // unbound object IDs (apps cannot bind ShellManager) trigger ViolationReason::UnknownObject
    // with zero mutation to live outputs, Indicator reserved rects, or Output event streams.
    // Bind Output on shell (oid(10)) so an open surviving subscriber watches for spurious Output events.
    send_call_ok(
        &mut core,
        shell,
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 1,
            interface: InterfaceId::Output.number(),
            new_id: oid(10),
            version: 1,
        },
        0,
        0,
    );
    let _ = pop_all_events(&mut core, app_a);
    let _ = pop_all_events(&mut core, app_b);
    let _ = pop_all_events(&mut core, shell);
    let ind_rect_before = core
        .indicator()
        .output_rect(kosmo_indicator::OutputKey::new(0));
    let app_a_unbound_add = encode_req(
        oid(2),
        Request::Shell(ShellRequest::AddLogicalOutput {
            queued_before: 0,
            x: 320,
            y: 0,
            width: 320,
            height: 200,
            transform: OutputTransform::Normal,
            scale_num: 1,
            scale_den: 1,
        }),
    );
    let app_b_unbound_remove = encode_req(
        oid(99),
        Request::Shell(ShellRequest::RemoveLogicalOutput {
            queued_before: 0,
            output_id: 1,
        }),
    );
    send_expect_violation(
        &mut core,
        app_a,
        &app_a_unbound_add,
        ViolationReason::UnknownObject,
        "non-shell app_a raw AddLogicalOutput to unbound ShellManager id",
    );
    send_expect_violation(
        &mut core,
        app_b,
        &app_b_unbound_remove,
        ViolationReason::UnknownObject,
        "non-shell app_b raw RemoveLogicalOutput to unbound object id",
    );
    assert_eq!(core.logical_outputs().len(), 1);
    assert_eq!(core.scene().output_count(), 1);
    assert_eq!(
        core.indicator()
            .output_rect(kosmo_indicator::OutputKey::new(0)),
        ind_rect_before
    );
    // Neither the surviving Output subscriber (shell) nor the closed app sessions received any Output events.
    assert!(
        !pop_all_events(&mut core, shell)
            .iter()
            .any(|(_, ev)| matches!(
                ev,
                Event::OutputGeometry { .. }
                    | Event::OutputModeChanged { .. }
                    | Event::OutputRemoved { .. }
                    | Event::OutputDone { .. }
            )),
        "non-shell output mutation attempts must not broadcast Output events to surviving subscribers"
    );
    assert!(core.pop_event(app_a).is_none());
    assert!(core.pop_event(app_b).is_none());
}

#[test]
fn primary_device_output_removal_migrates_views_dismisses_popup_and_preserves_status_bar_reflow() {
    let mut cfg = ServerConfig::v0_v2(Epoch::new(1));
    cfg.output_width = 320;
    cfg.output_height = 200;
    let pt = PolicyTable::new(cfg.quotas)
        .with_peer(PeerId(3), SessionRole::SHELL, None)
        .with_peer(PeerId(4), SessionRole::APPLICATION, None);
    let out_cfg = OutputConfig::new(Size::new(320, 200), Some(Rect::new(0, 0, 320, 24)));
    let mut core = ServerCore::new_with_output_configs(
        cfg,
        &[out_cfg],
        8,
        &[],
        pt,
        FullscreenPolicy::new(320, 200).with_trusted_reserved_height(24),
    )
    .unwrap();

    let shell = core.open_session(PeerId(3)).unwrap();
    let _ = establish_version(&mut core, shell, 2);
    let app = core.open_session(PeerId(4)).unwrap();
    let _ = establish_version(&mut core, app, 2);

    // Attach larger secondary device output 1 (640x480).
    let out1 = core
        .add_device_output(640, 480, 60_000)
        .expect("secondary device output");
    assert_eq!(out1.output_id, 1);

    // Create app view (view 1) and focused popup (view 2) on primary output 0.
    send_call_ok(
        &mut core,
        app,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(2),
            version: 2,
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
            version: 2,
            surface: oid(2),
        },
        0,
        0,
    );
    send_call_ok(
        &mut core,
        app,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(4),
            version: 2,
        },
        0,
        0,
    );
    send_call_ok(
        &mut core,
        app,
        ObjectId::SESSION,
        Request::CreatePopup {
            queued_before: 0,
            new_id: oid(5),
            version: 1,
            surface: oid(4),
            parent: oid(2),
            anchor_x: 10,
            anchor_y: 10,
            anchor_width: 20,
            anchor_height: 16,
            width: 80,
            height: 60,
        },
        0,
        0,
    );
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(2)));
    let gen_before = core.focus_generation();
    let _ = pop_all_events(&mut core, app);

    // Remove primary device output 0 -> output 1 promoted, popup dismissed with PopupDismissed,
    // focus restored to app view 1 with bumped FocusGen, and app view placed & configured at 640x456.
    assert!(core.remove_device_output(0));
    assert_eq!(core.focus_holder(), Some(kosmo_focus::ViewKey::new(1)));
    assert!(core.focus_generation() > gen_before);
    let pl = core
        .scene()
        .view(kosmo_scene::ViewKey::new(1))
        .unwrap()
        .placement
        .unwrap();
    assert_eq!(pl.output, OutputKey::new(1));
    assert_eq!(pl.rect, Rect::new(0, 24, 640, 456));
    let app_evts = pop_all_events(&mut core, app);
    assert!(
        app_evts
            .iter()
            .any(|(obj, ev)| *obj == oid(5) && matches!(ev, Event::PopupDismissed)),
        "popup on removed primary output 0 must receive PopupDismissed"
    );
    assert!(
        app_evts.iter().any(|(obj, ev)| *obj == oid(3)
            && matches!(
                ev,
                Event::AppViewConfigureV2 {
                    width: 640,
                    height: 456,
                    ..
                }
            )),
        "app migrated from removed primary output 0 must receive AppViewConfigureV2(640, 456)"
    );

    // Placing a full-width StatusBar (height 32) on promoted primary output 1 reflows app view to height 424.
    send_call_ok(
        &mut core,
        shell,
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: InterfaceId::ShellManager.number(),
            new_id: oid(2),
            version: 2,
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
            version: 2,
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
            version: 2,
            surface: oid(3),
            role: ShellSurfaceRole::StatusBar,
        }),
        0,
        0,
    );
    send_call_ok(
        &mut core,
        shell,
        oid(4),
        Request::Shell(ShellRequest::SetPlacementV2 {
            queued_before: 0,
            layer: ShellLayer::Shell,
            x: 0,
            y: 24,
            width: 640,
            height: 32,
            output_id: 1,
        }),
        0,
        0,
    );
    let app_after_bar = core
        .scene()
        .view(kosmo_scene::ViewKey::new(1))
        .unwrap()
        .placement
        .unwrap();
    assert_eq!(app_after_bar.output, OutputKey::new(1));
    assert_eq!(app_after_bar.rect, Rect::new(0, 56, 640, 424));
}
