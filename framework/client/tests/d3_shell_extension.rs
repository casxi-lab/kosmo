//! Cross-process privileged shell-extension tests driving `kosmo-client`
//! against `kosmo-server-headless` (`<sock>` and `<sock>.shell`).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "integration test harness and assertions"
)]

use std::fs::remove_file;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

use kosmo_client::host::HostClientTransport;
use kosmo_client::session::{ClientError, ClientEvent, ClientSession, ShellExtensionEvent};
use kosmo_client::transport::ClientTransport;
use kosmo_proto::{
    CallError, DamageRectList, Direction, Event, InterfaceId, MAX_FRAME, Message, ObjectId,
    RawDamageRect, ReplyStatus, Request, ShellLayer, ShellStopOutcome, ShellStopScope,
    ShellSurfaceRole, ShellViewRole, decode_with_interface, encode_request,
};
use kosmo_types::{BufferDesc, MonoTime, PixelFormat};

const CMD_STEP: u8 = 1;
const CMD_STOP: u8 = 5;

const MAX_STEP_ROUNDS: usize = 50_000;

static BINARY_PATH: OnceLock<PathBuf> = OnceLock::new();
static SOCKET_SEQ: AtomicU64 = AtomicU64::new(1);

fn repo_root() -> PathBuf {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    manifest
        .parent()
        .and_then(Path::parent)
        .expect("workspace parent")
        .to_path_buf()
}

fn headless_server_bin() -> &'static Path {
    BINARY_PATH
        .get_or_init(|| {
            let root = repo_root();
            let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned());
            let display_manifest = root.join("display").join("Cargo.toml");
            let status = Command::new(cargo)
                .args([
                    "build",
                    "--offline",
                    "--locked",
                    "--bin",
                    "kosmo-server-headless",
                ])
                .arg("--manifest-path")
                .arg(&display_manifest)
                .status()
                .expect("spawn cargo build for kosmo-server-headless");
            assert!(status.success(), "building kosmo-server-headless failed");
            let bin = root
                .join("display")
                .join("target")
                .join("debug")
                .join("kosmo-server-headless");
            assert!(bin.is_file(), "missing binary at {}", bin.display());
            bin
        })
        .as_path()
}

struct ServerProcess {
    child: Option<Child>,
    sock_path: String,
    shell_path: String,
    ctrl_path: String,
    ctrl: Option<UnixStream>,
}

impl ServerProcess {
    fn spawn(width: u32, height: u32, epoch: u64) -> Self {
        let seq = SOCKET_SEQ.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let dir = std::env::temp_dir();
        let sock = dir.join(format!("k-sh-{pid}-{seq}.sock"));
        let ctrl = dir.join(format!("k-sh-{pid}-{seq}.ctrl"));
        let sock_path = sock.to_str().expect("utf8 sock path").to_owned();
        let shell_path = format!("{sock_path}.shell");
        let ctrl_path = ctrl.to_str().expect("utf8 ctrl path").to_owned();

        assert!(
            sock_path.len() < 100 && shell_path.len() < 100 && ctrl_path.len() < 100,
            "Unix socket paths must stay below 100 bytes: {sock_path}, {shell_path}, {ctrl_path}"
        );
        let _ = remove_file(&sock_path);
        let _ = remove_file(&shell_path);
        let _ = remove_file(&ctrl_path);

        let bin = headless_server_bin();
        let mut child = Command::new(bin)
            .args([
                "--socket",
                &sock_path,
                "--control",
                &ctrl_path,
                "--width",
                &width.to_string(),
                "--height",
                &height.to_string(),
                "--epoch",
                &epoch.to_string(),
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn kosmo-server-headless");

        let mut ctrl_stream = None;
        for _ in 0..5_000_000 {
            match UnixStream::connect(&ctrl_path) {
                Ok(s) => {
                    ctrl_stream = Some(s);
                    break;
                }
                Err(_) => {
                    if let Ok(Some(status)) = child.try_wait() {
                        assert!(
                            status.success(),
                            "kosmo-server-headless exited prematurely: {status}"
                        );
                        break;
                    }
                    std::thread::yield_now();
                }
            }
        }
        let ctrl_stream = ctrl_stream.expect("timed out connecting to server control socket");
        Self {
            child: Some(child),
            sock_path,
            shell_path,
            ctrl_path,
            ctrl: Some(ctrl_stream),
        }
    }

    fn ctrl_mut(&mut self) -> &mut UnixStream {
        self.ctrl.as_mut().expect("control socket closed")
    }

    fn step_now(&mut self) -> (u64, u64) {
        let mut cmd = [0_u8; 9];
        cmd[0] = CMD_STEP;
        self.ctrl_mut().write_all(&cmd).expect("write CMD_STEP");
        let mut rep = [0_u8; 17];
        self.ctrl_mut()
            .read_exact(&mut rep)
            .expect("read CMD_STEP reply");
        assert_eq!(rep[0], 0);
        let req_delta = u64::from_le_bytes(rep[1..9].try_into().unwrap());
        let evt_delta = u64::from_le_bytes(rep[9..17].try_into().unwrap());
        (req_delta, evt_delta)
    }

    /// Pumps the server until `done` becomes true, failing if `MAX_STEP_ROUNDS` is exceeded.
    fn step_until(&mut self, done: &AtomicBool) {
        for _ in 0..MAX_STEP_ROUNDS {
            let (reqs, evts) = self.step_now();
            if done.load(Ordering::Acquire) {
                return;
            }
            if reqs == 0 && evts == 0 {
                std::thread::yield_now();
            }
        }
        assert!(
            done.load(Ordering::Acquire),
            "server stepping did not reach completion condition within {MAX_STEP_ROUNDS} rounds"
        );
    }

    fn stop(mut self) -> std::process::ExitStatus {
        let _ = self.ctrl_mut().write_all(&[CMD_STOP]);
        let mut rep = [0_u8; 1];
        let _ = self.ctrl_mut().read_exact(&mut rep);
        self.ctrl = None;
        let mut child = self.child.take().expect("child present");
        child.wait().expect("wait child exit")
    }
}

impl Drop for ServerProcess {
    fn drop(&mut self) {
        self.ctrl = None;
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = remove_file(&self.sock_path);
        let _ = remove_file(&self.shell_path);
        let _ = remove_file(&self.ctrl_path);
    }
}

struct DoneGuard<'a>(&'a AtomicBool);

impl Drop for DoneGuard<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

fn connect_host(path: &str, clock_ns: Arc<AtomicU64>) -> HostClientTransport {
    HostClientTransport::connect(path, move || {
        MonoTime::from_nanos(clock_ns.load(Ordering::Relaxed))
    })
    .expect("connect to kosmo-server-headless")
}

#[test]
fn app_session_rejects_shell_manager_and_remains_usable() {
    let mut srv = ServerProcess::spawn(800, 480, 1);
    let sock = srv.sock_path.clone();
    let clock = Arc::new(AtomicU64::new(100));
    let done = Arc::new(AtomicBool::new(false));
    let done_client = Arc::clone(&done);

    std::thread::scope(|scope| {
        let handle = scope.spawn(move || {
            let _done_guard = DoneGuard(&done_client);
            let transport = connect_host(&sock, clock);
            let mut session = ClientSession::connect(transport, 1, None).expect("app Hello");
            assert_eq!(session.welcome().has_shell_manager(), None);

            // High-level API rejects unoffered ShellManager without sending a wire frame.
            assert_eq!(
                session.bind_shell_manager(1, None),
                Err(ClientError::UnsupportedInterface)
            );

            // Raw wire Bind(0x0100) returns Reply(PermissionDenied, 0x0100) without closing.
            let raw_bind = Request::Bind {
                queued_before: session.queued_sent(),
                interface: InterfaceId::ShellManager.number(),
                version: 1,
                new_id: ObjectId::new(2).unwrap(),
            };
            let mut req_buf = [0_u8; MAX_FRAME];
            let req_len = encode_request(ObjectId::SESSION, &raw_bind, &mut req_buf).unwrap();
            let mut rep_buf = [0_u8; MAX_FRAME];
            let rep_len = session
                .transport_mut()
                .call(&req_buf[..req_len], None, &mut rep_buf, None)
                .expect("raw Bind reply");
            let (_, msg) = decode_with_interface(
                &rep_buf[..rep_len],
                InterfaceId::Session,
                1,
                Direction::Event,
            )
            .expect("decode Bind reply");
            assert_eq!(
                msg,
                Message::Event(Event::Reply {
                    status: ReplyStatus::Error(CallError::PermissionDenied),
                    detail: u32::from(InterfaceId::ShellManager.number()),
                })
            );

            // Session remains usable for ordinary application calls.
            let surf = session
                .create_surface(None)
                .expect("create_surface after denied Bind");
            let _view = session
                .create_app_view(surf, None)
                .expect("create_app_view after denied Bind");
        });

        srv.step_until(&done);
        handle.join().unwrap();
    });

    assert!(srv.stop().success());
}

#[test]
fn shell_session_privileges_singleton_placement_and_commit() {
    let mut srv = ServerProcess::spawn(800, 480, 1);
    let shell_sock = srv.shell_path.clone();
    let shell_sock2 = srv.shell_path.clone();
    let clock1 = Arc::new(AtomicU64::new(100));
    let clock2 = Arc::new(AtomicU64::new(100));
    let done = Arc::new(AtomicBool::new(false));
    let done_client = Arc::clone(&done);

    std::thread::scope(|scope| {
        let handle = scope.spawn(move || {
            let _done_guard = DoneGuard(&done_client);
            let mut shell1 =
                ClientSession::connect(connect_host(&shell_sock, clock1), 1, None).expect("shell1");
            assert_eq!(shell1.welcome().has_shell_manager(), Some(1));

            // Shell role cannot create AppView.
            let surf = shell1.create_surface(None).expect("shell1 surface");
            assert_eq!(
                shell1.create_app_view(surf, None),
                Err(ClientError::CallRejected {
                    status: ReplyStatus::Error(CallError::PermissionDenied),
                    detail: u32::from(InterfaceId::AppView.number()),
                })
            );

            // Second client on `<sock>.shell` has shell privilege withheld while shell1 is open.
            let shell2 = ClientSession::connect(connect_host(&shell_sock2, clock2), 1, None)
                .expect("shell2");
            assert_eq!(shell2.welcome().has_shell_manager(), None);
            drop(shell2);

            let mgr = shell1
                .bind_shell_manager(1, None)
                .expect("bind ShellManager");
            let shell_surf = shell1
                .create_shell_surface(mgr, surf, ShellSurfaceRole::StatusBar, None)
                .expect("create ShellSurface");

            // Initial reserved Configure arrives in shell_events, never in core pop_event().
            let mut got_initial_cfg = false;
            while !got_initial_cfg {
                shell1
                    .wait_any_events(None)
                    .expect("wait initial shell cfg");
                assert_eq!(
                    shell1.pop_event(),
                    None,
                    "core queue must hold zero shell events"
                );
                while let Some(ev) = shell1.pop_shell_event() {
                    if let ShellExtensionEvent::Configure {
                        shell_surface,
                        width,
                        height,
                    } = ev
                    {
                        assert_eq!((shell_surface, width, height), (shell_surf, 800, 480));
                        got_initial_cfg = true;
                    }
                }
            }

            // Disallowed layers (including Trusted) return PermissionDenied(0x0101) without closing.
            for bad_layer in [
                ShellLayer::Background,
                ShellLayer::Application,
                ShellLayer::Overlay,
                ShellLayer::Trusted,
            ] {
                assert_eq!(
                    shell1.set_shell_surface_placement(shell_surf, bad_layer, 0, 0, 800, 24, None,),
                    Err(ClientError::CallRejected {
                        status: ReplyStatus::Error(CallError::PermissionDenied),
                        detail: u32::from(InterfaceId::ShellSurface.number()),
                    })
                );
            }

            // Valid Shell layer placement succeeds and produces Configure(800, 24).
            shell1
                .set_shell_surface_placement(shell_surf, ShellLayer::Shell, 0, 0, 800, 24, None)
                .expect("valid Shell placement");
            let mut got_resized_cfg = false;
            while !got_resized_cfg {
                shell1.wait_any_events(None).expect("wait resized cfg");
                assert_eq!(shell1.pop_event(), None);
                while let Some(ev) = shell1.pop_shell_event() {
                    if ev
                        == (ShellExtensionEvent::Configure {
                            shell_surface: shell_surf,
                            width: 800,
                            height: 24,
                        })
                    {
                        got_resized_cfg = true;
                    }
                }
            }

            // Commit a buffer to the shell surface and await BufferReleased.
            let desc = BufferDesc::new(800, 24, 3200, PixelFormat::Rgba8Premul).unwrap();
            let buf = shell1.create_buffer(desc, None).expect("shell buffer");
            shell1.buffer_pixels_mut(buf).unwrap().fill(0x55);
            let mut dmg = DamageRectList::new();
            dmg.push(RawDamageRect::new(0, 0, 800, 24)).unwrap();
            let seq = shell1.commit(surf, buf, dmg).expect("shell commit");
            assert!(shell1.is_buffer_busy(buf));

            let mut got_released = false;
            while !got_released {
                shell1.wait_any_events(None).expect("wait buffer released");
                while let Some(ev) = shell1.pop_event() {
                    if ev
                        == (ClientEvent::BufferReleased {
                            buffer: buf,
                            commit_seq: seq,
                        })
                    {
                        got_released = true;
                    }
                }
                while shell1.pop_shell_event().is_some() {}
            }
            assert!(!shell1.is_buffer_busy(buf));

            // Clean object teardown.
            shell1.destroy_shell_surface(shell_surf).unwrap();
            shell1.destroy_shell_manager(mgr).unwrap();
            shell1.destroy_surface(surf).unwrap();
            shell1.destroy_buffer(buf).unwrap();
        });

        srv.step_until(&done);
        handle.join().unwrap();
    });

    assert!(srv.stop().success());
}

#[test]
fn shell_view_lifecycle_activation_and_stop_forwarding() {
    let mut srv = ServerProcess::spawn(800, 480, 1);
    let app_sock = srv.sock_path.clone();
    let shell_sock = srv.shell_path.clone();
    let done = Arc::new(AtomicBool::new(false));
    let done_client = Arc::clone(&done);

    std::thread::scope(|scope| {
        let handle = scope.spawn(move || {
            let _done_guard = DoneGuard(&done_client);
            let clock = Arc::new(AtomicU64::new(100));

            let mut shell =
                ClientSession::connect(connect_host(&shell_sock, Arc::clone(&clock)), 1, None)
                    .expect("shell connect");
            let mgr = shell.bind_shell_manager(1, None).expect("bind manager");

            // Create a shell surface so we learn the shell's own server session_id from ViewAppeared.
            let shell_surf_raw = shell.create_surface(None).unwrap();
            let shell_view = shell
                .create_shell_surface(mgr, shell_surf_raw, ShellSurfaceRole::StatusBar, None)
                .unwrap();
            let mut shell_session_id = None;
            while shell_session_id.is_none() {
                shell.wait_any_events(None).unwrap();
                while let Some(ev) = shell.pop_shell_event() {
                    if let ShellExtensionEvent::ViewAppeared {
                        session_id,
                        role: ShellViewRole::Shell,
                        ..
                    } = ev
                    {
                        shell_session_id = Some(session_id);
                    }
                }
            }
            let shell_session_id = shell_session_id.expect("shell session id");

            // Connect two application clients; attach a cancel handler on app1 to verify stop delivery.
            let app1_cancels = Arc::new(AtomicUsize::new(0));
            let app1_cancels_cb = Arc::clone(&app1_cancels);
            let mut t1 = connect_host(&app_sock, Arc::clone(&clock));
            t1.set_cancel_handler(move |_scope| {
                app1_cancels_cb.fetch_add(1, Ordering::Release);
            });
            let mut app1 = ClientSession::connect(t1, 1, None).expect("app1 connect");
            let s1 = app1.create_surface(None).unwrap();
            let _v1 = app1.create_app_view(s1, None).unwrap();

            let mut app2 =
                ClientSession::connect(connect_host(&app_sock, Arc::clone(&clock)), 1, None)
                    .expect("app2 connect");
            let s2 = app2.create_surface(None).unwrap();
            let _v2 = app2.create_app_view(s2, None).unwrap();

            // Shell receives ViewAppeared for both apps and ActiveViewChanged for app2.
            let mut app_views: Vec<(u64, u64)> = Vec::new();
            let mut latest_active: Option<(u64, u64)> = None;
            while app_views.len() < 2
                || latest_active.map(|(v, _)| v) != app_views.get(1).map(|(v, _)| *v)
            {
                shell.wait_any_events(None).unwrap();
                while let Some(ev) = shell.pop_shell_event() {
                    match ev {
                        ShellExtensionEvent::ViewAppeared {
                            view_id,
                            session_id,
                            role: ShellViewRole::Application,
                        } => {
                            app_views.push((view_id, session_id));
                        }
                        ShellExtensionEvent::ActiveViewChanged {
                            view_id,
                            session_id,
                            ..
                        } if view_id != 0 => {
                            latest_active = Some((view_id, session_id));
                        }
                        _ => {}
                    }
                }
            }
            let (app1_view, app1_sess) = app_views[0];
            let (app2_view, app2_sess) = app_views[1];
            assert_eq!(latest_active, Some((app2_view, app2_sess)));

            // Activate app1 via ShellManager.ActivateView -> ActiveViewChanged switches to app1.
            shell
                .activate_view(mgr, app1_view, None)
                .expect("activate app1");
            let mut activated_app1 = false;
            while !activated_app1 {
                shell.wait_any_events(None).unwrap();
                while let Some(ev) = shell.pop_shell_event() {
                    if let ShellExtensionEvent::ActiveViewChanged {
                        view_id,
                        session_id,
                        ..
                    } = ev
                        && view_id == app1_view
                        && session_id == app1_sess
                    {
                        activated_app1 = true;
                    }
                }
            }

            // Negative RequestStop: self-stop -> PermissionDenied(0x0100), unknown -> InvalidArgument(0).
            assert_eq!(
                shell.request_stop(mgr, shell_session_id, ShellStopScope::FocusedJobs, None),
                Err(ClientError::CallRejected {
                    status: ReplyStatus::Error(CallError::PermissionDenied),
                    detail: u32::from(InterfaceId::ShellManager.number()),
                })
            );
            assert_eq!(
                shell.request_stop(mgr, 999_999, ShellStopScope::FocusedJobs, None),
                Err(ClientError::CallRejected {
                    status: ReplyStatus::Error(CallError::InvalidArgument),
                    detail: 0,
                })
            );

            // Positive RequestStop: explicit app1 session AND foreground (0) both report Accepted.
            shell
                .request_stop(mgr, app1_sess, ShellStopScope::FocusedJobs, None)
                .expect("request_stop explicit app1");
            shell
                .request_stop(mgr, 0, ShellStopScope::FocusedJobs, None)
                .expect("request_stop foreground");
            let mut accepted_stops = 0_usize;
            while accepted_stops < 2 {
                shell.wait_any_events(None).unwrap();
                while let Some(ev) = shell.pop_shell_event() {
                    if let ShellExtensionEvent::StopReported {
                        stop_id,
                        outcome: ShellStopOutcome::Accepted,
                    } = ev
                    {
                        assert!(stop_id >= 1);
                        accepted_stops += 1;
                    }
                }
            }
            // Drain app1 to observe transport cancel delivery from HostStopPort.
            while app1_cancels.load(Ordering::Acquire) == 0 {
                app1.wait_events(None).expect("wait app1 cancel");
                while app1.pop_event().is_some() {}
            }
            assert!(app1_cancels.load(Ordering::Acquire) >= 1);

            // Close app1 -> shell observes ViewDisappeared(app1) and fallback ActiveViewChanged(app2).
            drop(app1);
            let mut saw_disappeared = false;
            let mut saw_fallback = false;
            while !saw_disappeared || !saw_fallback {
                shell.wait_any_events(None).unwrap();
                while let Some(ev) = shell.pop_shell_event() {
                    match ev {
                        ShellExtensionEvent::ViewDisappeared {
                            view_id,
                            session_id,
                        } if view_id == app1_view && session_id == app1_sess => {
                            saw_disappeared = true;
                        }
                        ShellExtensionEvent::ActiveViewChanged {
                            view_id,
                            session_id,
                            ..
                        } if view_id == app2_view && session_id == app2_sess => {
                            saw_fallback = true;
                        }
                        _ => {}
                    }
                }
            }

            // Clean teardown.
            drop(app2);
            shell.destroy_shell_surface(shell_view).unwrap();
            shell.destroy_shell_manager(mgr).unwrap();
            shell.destroy_surface(shell_surf_raw).unwrap();
        });

        srv.step_until(&done);
        handle.join().unwrap();
    });

    assert!(srv.stop().success());
}
