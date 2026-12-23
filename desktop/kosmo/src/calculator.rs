//! The subcommand `calc`: the one-line calculator on the headless backend
//! or connected to a display server via `--display <path>`.

use std::io::Write;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::sync::Arc;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::sync::atomic::{AtomicUsize, Ordering};

use kosmo_calc::{
    CalcProgressAnimation, Calculator, ClipboardOfferSource, Jobs, headless_backend, main_surface,
    run_animated, step_animated_round,
};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use kosmo_calc::{SURFACE_FORMAT, resources};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use kosmo_sdk::kosmo_backend_display::DisplayBackend;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use kosmo_sdk::kosmo_client::{
    HostClientTransport, ReconnectPolicy, TransportError, host_backoff_wait,
};
use kosmo_sdk::kosmo_jobs::JobBackend;
use kosmo_sdk::kosmo_jobs::stub::HostStub;
use kosmo_sdk::kosmo_math_kalyx::KalyxPreparer;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use kosmo_sdk::kosmo_platform::{Capabilities, PlatformError, SurfaceRole};
use kosmo_sdk::kosmo_platform::{Clock, Platform, SurfacePort, SurfaceRequest, WaitEnd};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use kosmo_sdk::kosmo_ui::ExitReason;
use kosmo_sdk::kosmo_ui::{ExitStatus, Shell};

use crate::clock::HostClock;
use crate::terminal::job_layer;

/// The calculator in its shell, with the job layer of the terminal.
type CalcShell = Shell<Calculator<HostStub<KalyxPreparer>>>;

/// Runs the one-line calculator `kosmo-calc` and writes its view model
/// record to `output`, each line followed by a line feed, and gives the
/// exit code.
///
/// The calculator runs in the shell of the framework on the headless
/// backend, which the crate `kosmo-calc` builds with its main surface and
/// the three fonts of `kosmo-text`, through the single-round entry until it
/// is idle; its jobs run on the job layer of the terminal, the host stub
/// with the kalyx runner, on the monotonic clock of the host. It takes no
/// input, so it submits no job, and the backend's virtual clock stays at
/// zero. The job layer is shut down before the record is written, so its
/// worker thread has ended.
///
/// The exit code is 0 when the record was written and flushed, and 1 when
/// the job layer could not start its worker thread or open a session, the
/// backend or a round failed, with the reason on `errors`, or writing
/// failed.
pub(crate) fn calculator(output: &mut dyn Write, errors: &mut dyn Write) -> u8 {
    let layer = match job_layer(Box::new(HostClock::new())) {
        Ok(layer) => layer,
        Err(reason) => return failed(errors, &reason.to_string()),
    };
    // A job layer that opens no session is dropped, which shuts it down.
    let jobs = match Jobs::new(layer) {
        Ok(jobs) => jobs,
        Err(reason) => {
            return failed(
                errors,
                &format!("the job layer opened no session: {reason}"),
            );
        }
    };
    let mut shell = Shell::new(Calculator::new(jobs.session()), jobs);
    let ran = run(&mut shell);
    shell.port_mut().shutdown();
    if let Err(reason) = ran {
        return failed(errors, &reason);
    }
    let mut record = String::new();
    for line in shell.app().record() {
        record.push_str(&line);
        record.push('\n');
    }
    match output
        .write_all(record.as_bytes())
        .and_then(|()| output.flush())
    {
        Ok(()) => 0,
        Err(_) => 1,
    }
}

/// Creates the headless backend with the calculator's main surface and
/// runs `shell` on it through the frame-clock-aware round loop until idle.
fn run(shell: &mut CalcShell) -> Result<(), String> {
    let mut backend = headless_backend().ok_or("the headless backend was not built")?;
    let request = main_surface().ok_or("the main surface has no valid size")?;
    let surface = backend
        .create_surface(request)
        .map_err(|error| format!("the main surface was not created: {error}"))?;
    let mut progress = CalcProgressAnimation::new();
    for _ in 0..kosmo_calc::MAX_ROUNDS {
        let due = shell
            .next_deadline()
            .is_some_and(|deadline| deadline <= backend.now());
        let quiet = !shell.has_receipts() && !due;
        let deadline = shell.next_deadline();
        let end = step_animated_round(shell, &mut backend, surface, deadline, &mut progress)
            .map_err(|error| format!("a round failed: {error}"))?;
        let after_due = shell
            .next_deadline()
            .is_some_and(|deadline| deadline <= backend.now());
        let done = !shell.has_receipts() && !after_due && shell.port().unfinished() == 0;
        if quiet && end.wait == WaitEnd::Idle && done {
            return Ok(());
        }
    }
    Err(format!(
        "the calculator was not idle after {} rounds",
        kosmo_calc::MAX_ROUNDS
    ))
}

/// Runs the calculator on `platform` through `kosmo-calc`'s frame-clock-aware
/// loop (`run_animated`), used by `kosmo calc --display <path>`.
fn run_calculator_on_platform<B: JobBackend, P: Platform + ClipboardOfferSource>(
    platform: &mut P,
    jobs: Jobs<B>,
    surface: SurfaceRequest,
) -> ExitStatus {
    let session = jobs.session();
    run_animated(platform, Calculator::new(session), jobs, surface)
}

/// Runs the one-line calculator as a client of the display server listening at
/// `socket_path` until the server disconnects or a fatal error occurs.
///
/// The exit code is 1 when connecting fails, the display server disconnects,
/// or the job layer / runtime stops with an error, writing a single diagnostic
/// line to `errors` and shutting down the job layer cleanly without panicking.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn calculator_display(socket_path: &str, errors: &mut dyn Write) -> u8 {
    let clock = HostClock::new();
    let transport_clock = clock.clone();
    let mut transport =
        match HostClientTransport::connect(socket_path, move || transport_clock.now_mono()) {
            Ok(transport) => transport,
            Err(reason) => {
                return failed(
                    errors,
                    &format!("could not connect to display server: {reason}"),
                );
            }
        };

    let cancel_signal = Arc::new(AtomicUsize::new(0));
    let signal_for_handler = Arc::clone(&cancel_signal);
    transport.set_cancel_handler(move |_scope| {
        signal_for_handler.fetch_add(1, Ordering::Release);
    });

    let owned_socket = socket_path.to_owned();
    let reconnect_clock = clock.clone();
    let reconnect_cancel = Arc::clone(&cancel_signal);
    let backend_clock = clock.clone();
    let mut backend = match DisplayBackend::from_transport_with_reconnect(
        transport,
        move || backend_clock.now_mono(),
        resources(),
        ReconnectPolicy::host_default(),
        move || {
            let clk = reconnect_clock.clone();
            let mut next = HostClientTransport::connect(&owned_socket, move || clk.now_mono())
                .map_err(|_| TransportError::Closed)?;
            let sig = Arc::clone(&reconnect_cancel);
            next.set_cancel_handler(move |_scope| {
                sig.fetch_add(1, Ordering::Release);
            });
            Ok(next)
        },
        host_backoff_wait,
    ) {
        Ok(backend) => backend,
        Err(PlatformError::Disconnected) => return failed(errors, "display server disconnected"),
        Err(reason) => return failed(errors, &format!("display backend failed: {reason}")),
    };

    let caps = backend.caps();
    let format = if caps.accepts(SURFACE_FORMAT) {
        SURFACE_FORMAT
    } else if let Some(&fallback) = caps.formats().first() {
        fallback
    } else {
        return failed(
            errors,
            "display server advertised no supported pixel format",
        );
    };
    let surface = SurfaceRequest {
        role: SurfaceRole::Main,
        size: caps.output(),
        format,
    };

    let layer = match job_layer(Box::new(clock)) {
        Ok(layer) => layer,
        Err(reason) => return failed(errors, &reason.to_string()),
    };
    // A job layer that opens no session is dropped, which shuts it down.
    let jobs = match Jobs::with_cancel_signal(layer, cancel_signal) {
        Ok(jobs) => jobs,
        Err(reason) => {
            return failed(
                errors,
                &format!("the job layer opened no session: {reason}"),
            );
        }
    };

    // `run_calculator_on_platform` drives `Calculator` via `run_animated`
    // (`CalcProgressAnimation` + `step_animated_round`), destroys the main
    // surface before `backend.shutdown()`, and drops `Jobs` -> `JobLayer::drop`
    // (which shuts down and joins the worker thread) before returning.
    let status = run_calculator_on_platform(&mut backend, jobs, surface);
    match status.reason {
        ExitReason::Disconnected => failed(errors, "display server disconnected"),
        ExitReason::MissingResource(id) => {
            failed(errors, &format!("missing required resource: {}", id.name()))
        }
        ExitReason::Failed(error) => failed(errors, &error.to_string()),
        _ => failed(errors, "display session ended"),
    }
}

/// Fallback on targets without Unix-domain-socket display transport.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(crate) fn calculator_display(_socket_path: &str, errors: &mut dyn Write) -> u8 {
    failed(
        errors,
        "display server transport is unsupported on this target",
    )
}

/// Writes `reason` to `errors` and gives the exit code 1.
fn failed(errors: &mut dyn Write, reason: &str) -> u8 {
    // Exits with 1 whether or not the reason can be written.
    let _ = writeln!(errors, "kosmo: {reason}");
    1
}

#[cfg(test)]
mod tests {
    use kosmo_sdk::kosmo_ui::SurfaceId;

    use super::*;

    /// The calculator in its shell, on the job layer of the terminal.
    fn shell() -> CalcShell {
        let layer = job_layer(Box::new(HostClock::new())).expect("the worker thread starts");
        let jobs = Jobs::new(layer).expect("the job layer opens a session");
        Shell::new(Calculator::new(jobs.session()), jobs)
    }

    #[test]
    fn the_calculator_runs_rounds_until_its_surface_has_the_focus() {
        // The headless backend numbers its surfaces from 1, so the main
        // surface is 1. The backend queues its configuration and the focus
        // when it creates the surface, and only a round takes them.
        let main = SurfaceId::new(1);
        let mut idle = shell();
        assert_eq!(idle.runtime().focus(main), None, "a shell that never ran");
        idle.port_mut().shutdown();

        let mut ran = shell();
        let result = run(&mut ran);
        ran.port_mut().shutdown();
        assert_eq!(result, Ok(()));
        let focus = ran.runtime().focus(main);
        assert!(focus.is_some_and(|(_, holds)| holds), "{focus:?}");
    }

    #[test]
    fn calculator_display_entrypoint_drives_progress_indicator_and_returns_idle() {
        use std::collections::BTreeMap;

        use kosmo_calc::{PROGRESS_NAME, SURFACE_HEIGHT, SURFACE_WIDTH};
        use kosmo_sdk::kosmo_jobs::controllable::{ControllableBackend, Gate, Plan, Release};
        use kosmo_sdk::kosmo_jobs::{
            EchoedVersions, ErrorClass, JobClock, JobLayer, OutcomeKind, RequestReport,
        };
        use kosmo_sdk::kosmo_platform::accesskit::{Node, NodeId, Role, TreeUpdate};
        use kosmo_sdk::kosmo_platform::{
            AccessibilitySink, ClipboardData, ClipboardPort, ClipboardSnapshot, EventSource,
            FrameHint, PixelBufferMut, PixelSize, PlatformCaps, PlatformEvent, Presenter,
            ResourceId, ResourceProvider, Stamp,
        };
        use kosmo_sdk::kosmo_types::{
            BufferDesc, DamageRect, Epoch, FocusGen, HidUsage, KeyAction, KeyEvent, KeyMeaning,
            ModSet, MonoTime, NamedKey,
        };

        struct StillClock;
        impl JobClock for StillClock {
            fn now(&mut self) -> u64 {
                0
            }
            fn fork(&self) -> Box<dyn JobClock> {
                Box::new(StillClock)
            }
        }

        // Scripted `Platform` driving `run_calculator_on_platform` (`calculator_display`'s
        // exact runner) through: idle -> submit job 1 (gated with `Release::OnCancel`) ->
        // frame tick (observes `Role::ProgressIndicator` reachable from root) -> Cancel ->
        // `Role::ProgressIndicator` removed -> idle (0 frame requests / 0 presents) ->
        // submit ungated job 2 (normal completion) -> idle (0 frame requests / 0 presents)
        // -> disconnect.
        struct ScriptedPlatform {
            caps: PlatformCaps,
            resources: BTreeMap<ResourceId, Vec<u8>>,
            now: MonoTime,
            buffer: Vec<u8>,
            desc: BufferDesc,
            surface: Option<SurfaceId>,
            stage: u32,
            frame_requests: u64,
            presents: u64,
            idle_frame_requests_after_cancel: Option<u64>,
            idle_presents_after_cancel: Option<u64>,
            idle_frame_requests_after_complete: Option<u64>,
            idle_presents_after_complete: Option<u64>,
            saw_progress_while_running: bool,
            root_id: Option<NodeId>,
            a11y_nodes: BTreeMap<NodeId, Node>,
        }

        impl ScriptedPlatform {
            fn progress_reachable_from_root(&self) -> bool {
                let Some(root) = self.root_id else {
                    return false;
                };
                let mut stack = vec![root];
                while let Some(id) = stack.pop() {
                    if let Some(node) = self.a11y_nodes.get(&id) {
                        if node.role() == Role::ProgressIndicator
                            && node.label() == Some(PROGRESS_NAME)
                        {
                            return true;
                        }
                        stack.extend(node.children().iter().copied());
                    }
                }
                false
            }
        }

        impl Capabilities for ScriptedPlatform {
            fn caps(&self) -> PlatformCaps {
                self.caps
            }
        }
        impl Clock for ScriptedPlatform {
            fn now(&self) -> MonoTime {
                self.now
            }
        }
        impl ResourceProvider for ScriptedPlatform {
            fn resource(&self, id: ResourceId) -> Result<&[u8], PlatformError> {
                self.resources
                    .get(&id)
                    .map(Vec::as_slice)
                    .ok_or(PlatformError::NotFound)
            }
        }
        impl SurfacePort for ScriptedPlatform {
            fn create_surface(&mut self, _: SurfaceRequest) -> Result<SurfaceId, PlatformError> {
                let id = SurfaceId::new(1);
                self.surface = Some(id);
                Ok(id)
            }
            fn destroy_surface(&mut self, _: SurfaceId) -> Result<(), PlatformError> {
                self.surface = None;
                Ok(())
            }
        }
        impl Presenter for ScriptedPlatform {
            fn buffer(&mut self, _: SurfaceId) -> Result<PixelBufferMut<'_>, PlatformError> {
                Ok(PixelBufferMut {
                    desc: self.desc,
                    bytes: &mut self.buffer,
                })
            }
            fn present(&mut self, _: SurfaceId, _: &[DamageRect]) -> Result<(), PlatformError> {
                self.presents += 1;
                Ok(())
            }
            fn request_frame(&mut self, _: SurfaceId) -> Result<(), PlatformError> {
                self.frame_requests += 1;
                Ok(())
            }
        }
        impl ClipboardPort for ScriptedPlatform {
            fn set_clipboard(
                &mut self,
                _: SurfaceId,
                _: ClipboardSnapshot,
            ) -> Result<(), PlatformError> {
                Err(PlatformError::Unsupported)
            }
            fn get_clipboard(
                &mut self,
                _: SurfaceId,
                _: &str,
            ) -> Result<Option<ClipboardData>, PlatformError> {
                Err(PlatformError::Unsupported)
            }
        }
        impl AccessibilitySink for ScriptedPlatform {
            fn update(&mut self, _: SurfaceId, update: TreeUpdate) -> Result<(), PlatformError> {
                if let Some(tree) = update.tree {
                    self.root_id = Some(tree.root);
                }
                for (id, node) in update.nodes {
                    self.a11y_nodes.insert(id, node);
                }
                if self.progress_reachable_from_root() {
                    self.saw_progress_while_running = true;
                }
                Ok(())
            }
        }
        impl EventSource for ScriptedPlatform {
            fn wait(
                &mut self,
                _: Option<MonoTime>,
                out: &mut Vec<PlatformEvent>,
            ) -> Result<WaitEnd, PlatformError> {
                let surface = self.surface.unwrap_or(SurfaceId::new(1));
                let stamp = Stamp::new(Epoch::new(1), FocusGen::new(1));
                let step = self.stage;
                self.stage += 1;
                match step {
                    0 => {
                        out.push(PlatformEvent::Configure {
                            surface,
                            size: self.caps.output(),
                        });
                        out.push(PlatformEvent::FocusIn { surface, stamp });
                        Ok(WaitEnd::Events)
                    }
                    1 => {
                        out.push(PlatformEvent::Released { surface });
                        Ok(WaitEnd::Events)
                    }
                    2 => {
                        for (i, ch) in ['1', '+', '1'].into_iter().enumerate() {
                            self.now = self.now.saturating_add_nanos(10_000_000);
                            out.push(PlatformEvent::Key {
                                surface,
                                stamp,
                                event: KeyEvent {
                                    usage: HidUsage::new(
                                        0x07,
                                        0x1e + u16::try_from(i).unwrap_or(0),
                                    ),
                                    meaning: KeyMeaning::Char(ch),
                                    mods: ModSet::EMPTY,
                                    action: KeyAction::Press,
                                    time: self.now,
                                    synthetic: false,
                                },
                            });
                        }
                        self.now = self.now.saturating_add_nanos(10_000_000);
                        out.push(PlatformEvent::Key {
                            surface,
                            stamp,
                            event: KeyEvent {
                                usage: HidUsage::new(0x07, 0x28),
                                meaning: KeyMeaning::Named(NamedKey::EXECUTE),
                                mods: ModSet::EMPTY,
                                action: KeyAction::Press,
                                time: self.now,
                                synthetic: false,
                            },
                        });
                        Ok(WaitEnd::Events)
                    }
                    3 => {
                        out.push(PlatformEvent::Released { surface });
                        Ok(WaitEnd::Events)
                    }
                    4 => {
                        // Deliver Frame hint while job 1 waits at Gate::Between(0) ->
                        // `Role::ProgressIndicator` appears in the accessibility tree.
                        self.now = self.now.saturating_add_nanos(16_666_667);
                        out.push(PlatformEvent::Released { surface });
                        out.push(PlatformEvent::Frame {
                            surface,
                            hint: FrameHint {
                                target_time: self.now,
                                interval_ns: 16_666_667,
                            },
                        });
                        Ok(WaitEnd::Events)
                    }
                    5 => {
                        // Cancel job 1 (`Release::OnCancel` unblocks the gate immediately).
                        self.now = self.now.saturating_add_nanos(10_000_000);
                        out.push(PlatformEvent::Released { surface });
                        out.push(PlatformEvent::Key {
                            surface,
                            stamp,
                            event: KeyEvent {
                                usage: HidUsage::new(0x07, 0x29),
                                meaning: KeyMeaning::Named(NamedKey::CANCEL),
                                mods: ModSet::EMPTY,
                                action: KeyAction::Press,
                                time: self.now,
                                synthetic: false,
                            },
                        });
                        Ok(WaitEnd::Events)
                    }
                    6..=9 => {
                        out.push(PlatformEvent::Released { surface });
                        self.now = self.now.saturating_add_nanos(20_000_000);
                        Ok(WaitEnd::Events)
                    }
                    10 => {
                        self.idle_frame_requests_after_cancel = Some(self.frame_requests);
                        self.idle_presents_after_cancel = Some(self.presents);
                        self.now = self.now.saturating_add_nanos(50_000_000);
                        Ok(WaitEnd::Idle)
                    }
                    11..=12 => {
                        self.now = self.now.saturating_add_nanos(50_000_000);
                        Ok(WaitEnd::Idle)
                    }
                    13 => {
                        // Verify idle after cancel, then submit ungated job 2 for normal completion.
                        assert_eq!(
                            Some(self.frame_requests),
                            self.idle_frame_requests_after_cancel,
                            "zero frame requests while idle after cancel"
                        );
                        assert_eq!(
                            Some(self.presents),
                            self.idle_presents_after_cancel,
                            "zero presents while idle after cancel"
                        );
                        self.now = self.now.saturating_add_nanos(10_000_000);
                        out.push(PlatformEvent::Key {
                            surface,
                            stamp,
                            event: KeyEvent {
                                usage: HidUsage::new(0x07, 0x28),
                                meaning: KeyMeaning::Named(NamedKey::EXECUTE),
                                mods: ModSet::EMPTY,
                                action: KeyAction::Press,
                                time: self.now,
                                synthetic: false,
                            },
                        });
                        Ok(WaitEnd::Events)
                    }
                    14..=17 => {
                        out.push(PlatformEvent::Released { surface });
                        self.now = self.now.saturating_add_nanos(20_000_000);
                        Ok(WaitEnd::Events)
                    }
                    18 => {
                        self.idle_frame_requests_after_complete = Some(self.frame_requests);
                        self.idle_presents_after_complete = Some(self.presents);
                        self.now = self.now.saturating_add_nanos(50_000_000);
                        Ok(WaitEnd::Idle)
                    }
                    19..=20 => {
                        self.now = self.now.saturating_add_nanos(50_000_000);
                        Ok(WaitEnd::Idle)
                    }
                    _ => Err(PlatformError::Disconnected),
                }
            }
        }
        impl Platform for ScriptedPlatform {
            fn shutdown(&mut self) -> Result<(), PlatformError> {
                Ok(())
            }
        }
        impl ClipboardOfferSource for ScriptedPlatform {
            fn clipboard_offer_types(&self) -> &[String] {
                &[]
            }
        }

        let mut controllable = ControllableBackend::new();
        let report1 = RequestReport::new(
            OutcomeKind::Value,
            ErrorClass::NoError,
            Some(b"value\t3\t0\t0\t2\n".to_vec()),
            EchoedVersions::new(3, 0, 0),
        );
        let report2 = RequestReport::new(
            OutcomeKind::Value,
            ErrorClass::NoError,
            Some(b"value\t3\t0\t0\t2\n".to_vec()),
            EchoedVersions::new(3, 0, 0),
        );
        controllable.plan(
            0,
            Plan::new()
                .request(report1)
                .gate(Gate::Between(0), Release::OnCancel),
        );
        controllable.plan(1, Plan::new().request(report2));
        let layer = JobLayer::new(controllable, Box::new(StillClock));
        let jobs = Jobs::new(layer).expect("open job session");
        let size = PixelSize::new(SURFACE_WIDTH, SURFACE_HEIGHT).expect("valid surface size");
        let desc = BufferDesc::new(
            SURFACE_WIDTH,
            SURFACE_HEIGHT,
            SURFACE_WIDTH * 4,
            SURFACE_FORMAT,
        )
        .expect("valid desc");
        let mut platform = ScriptedPlatform {
            caps: PlatformCaps::new(vec![SURFACE_FORMAT], size),
            resources: resources(),
            now: MonoTime::ZERO,
            buffer: vec![0; usize::try_from(desc.byte_len()).expect("len")],
            desc,
            surface: None,
            stage: 0,
            frame_requests: 0,
            presents: 0,
            idle_frame_requests_after_cancel: None,
            idle_presents_after_cancel: None,
            idle_frame_requests_after_complete: None,
            idle_presents_after_complete: None,
            saw_progress_while_running: false,
            root_id: None,
            a11y_nodes: BTreeMap::new(),
        };
        let status =
            run_calculator_on_platform(&mut platform, jobs, main_surface().expect("main surface"));
        assert_eq!(status.reason, ExitReason::Disconnected);
        assert_eq!(status.shutdown, Ok(()));
        assert!(
            platform.frame_requests >= 1,
            "calculator_display runner must issue request_frame while job runs"
        );
        assert!(
            platform.saw_progress_while_running,
            "calculator_display runner must expose Role::ProgressIndicator while job runs"
        );
        assert!(
            !platform.progress_reachable_from_root(),
            "Role::ProgressIndicator must disappear once jobs finish"
        );
        assert_eq!(
            Some(platform.frame_requests),
            platform.idle_frame_requests_after_complete,
            "zero frame requests once returned to idle after completion"
        );
        assert_eq!(
            Some(platform.presents),
            platform.idle_presents_after_complete,
            "zero frames presented once returned to idle after completion"
        );
    }
}
