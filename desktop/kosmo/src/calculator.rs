//! The subcommand `calc`: the one-line calculator on the headless backend
//! or connected to a display server via `--display <path>`.

use std::io::Write;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::sync::Arc;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::sync::atomic::{AtomicUsize, Ordering};

use kosmo_calc::{Calculator, Jobs, headless_backend, main_surface, run_to_idle};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use kosmo_calc::{SURFACE_FORMAT, resources};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use kosmo_sdk::kosmo_backend_display::DisplayBackend;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use kosmo_sdk::kosmo_client::HostClientTransport;
use kosmo_sdk::kosmo_jobs::stub::HostStub;
use kosmo_sdk::kosmo_math_kalyx::KalyxPreparer;
use kosmo_sdk::kosmo_platform::SurfacePort;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use kosmo_sdk::kosmo_platform::{Capabilities, PlatformError, SurfaceRequest, SurfaceRole};
use kosmo_sdk::kosmo_ui::Shell;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use kosmo_sdk::kosmo_ui::{ExitReason, run as run_ui};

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
/// the two fonts of `kosmo-text`, through the single-round entry until it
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
/// runs `shell` on it until the calculator is idle.
fn run(shell: &mut CalcShell) -> Result<(), String> {
    let mut backend = headless_backend().ok_or("the headless backend was not built")?;
    let surface = main_surface().ok_or("the main surface has no valid size")?;
    backend
        .create_surface(surface)
        .map_err(|error| format!("the main surface was not created: {error}"))?;
    run_to_idle(shell, &mut backend).map_err(|error| error.to_string())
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

    let backend_clock = clock.clone();
    let mut backend = match DisplayBackend::from_transport(
        transport,
        move || backend_clock.now_mono(),
        resources(),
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

    // `run_ui` owns `jobs` inside `Shell`, destroys the main surface before
    // `backend.shutdown()`, and drops `Jobs` -> `JobLayer::drop` (which shuts
    // down and joins the worker thread) before returning.
    let status = run_ui(&mut backend, Calculator::new(jobs.session()), jobs, surface);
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
}
