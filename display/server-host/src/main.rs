//! Nested host display server binary (`kosmo-server-host`).
//!
//! CLI:
//!   `kosmo-server-host [--socket <path>] [--width <u32>] [--height <u32>] [--scale <u32>] [--refresh-mhz <u32>] [--format <fmt>] [--epoch <u64>] [-- <client-cmd> [args...]]`

#![forbid(unsafe_code)]

use std::env::args;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::env::var;
use std::process::{Command, ExitCode, id as process_id};
use std::time::Instant;

use kosmo_server::{
    DEFAULT_STOP_KEY, DeviceEpoch, HostPartsMut, PixelFormatSet, ServerHost, ServerLoop,
    ServerLoopConfig, ServerWaitEnd,
};
use kosmo_server_headless::{
    DEFAULT_HOST_MAX_PEERS, DEFAULT_REFRESH_MHZ, FullscreenPolicy, HostServerTransport,
    HostStopPort, SocketGuard, format_named, host_policy_table, unlink_socket_pair,
};
use kosmo_server_host::{
    DEFAULT_HEIGHT, DEFAULT_WIDTH, NestedCommitTiming, NestedDisplayConfig, NestedDisplayDevice,
    NestedInputDevice, NestedServerHost, WindowSpec, WinitWindowHandle, run_winit_session,
};
use kosmo_types::{BufferDesc, Epoch, MonoTime, PixelFormat};

#[derive(Clone, Debug, PartialEq, Eq)]
struct ClientLaunch {
    program: String,
    args: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct CliConfig {
    socket: String,
    width: u32,
    height: u32,
    scale: u32,
    refresh_mhz: u32,
    format: PixelFormat,
    epoch: u64,
    client: Option<ClientLaunch>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CliError {
    MissingValue,
    UnknownArgument,
    InvalidValue,
    MissingRuntimeDir,
    EmptyClientCommand,
}

fn runtime_dir_from_env() -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        var("XDG_RUNTIME_DIR").ok()
    }
    #[cfg(target_os = "macos")]
    {
        var("TMPDIR").ok()
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        None
    }
}

fn default_socket_path(runtime_dir: &str, pid: u32) -> Result<String, CliError> {
    if runtime_dir.is_empty() {
        return Err(CliError::MissingRuntimeDir);
    }
    let trimmed = runtime_dir.trim_end_matches('/');
    Ok(format!("{trimmed}/kosmo-display-{pid}.sock"))
}

fn parse_format(raw: &str) -> Result<PixelFormat, CliError> {
    let normalized = raw.to_ascii_lowercase();
    format_named(&normalized).ok_or(CliError::InvalidValue)
}

fn parse_cli<I, F>(args: I, runtime_dir: F, pid: u32) -> Result<CliConfig, CliError>
where
    I: IntoIterator<Item = String>,
    F: FnOnce() -> Option<String>,
{
    let mut iter = args.into_iter();
    let mut socket: Option<String> = None;
    let mut width: u32 = DEFAULT_WIDTH;
    let mut height: u32 = DEFAULT_HEIGHT;
    let mut scale: u32 = 1;
    let mut refresh_mhz: u32 = DEFAULT_REFRESH_MHZ;
    let mut format = PixelFormat::Xrgb8888;
    let mut epoch: u64 = 1;
    let mut client: Option<ClientLaunch> = None;

    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--socket" => {
                let value = iter.next().ok_or(CliError::MissingValue)?;
                if value.is_empty() {
                    return Err(CliError::InvalidValue);
                }
                socket = Some(value);
            }
            "--width" => {
                let raw = iter.next().ok_or(CliError::MissingValue)?;
                width = raw.parse::<u32>().map_err(|_| CliError::InvalidValue)?;
            }
            "--height" => {
                let raw = iter.next().ok_or(CliError::MissingValue)?;
                height = raw.parse::<u32>().map_err(|_| CliError::InvalidValue)?;
            }
            "--scale" => {
                let raw = iter.next().ok_or(CliError::MissingValue)?;
                scale = raw.parse::<u32>().map_err(|_| CliError::InvalidValue)?;
            }
            "--refresh-mhz" => {
                let raw = iter.next().ok_or(CliError::MissingValue)?;
                refresh_mhz = raw.parse::<u32>().map_err(|_| CliError::InvalidValue)?;
            }
            "--format" => {
                let raw = iter.next().ok_or(CliError::MissingValue)?;
                format = parse_format(&raw)?;
            }
            "--epoch" => {
                let raw = iter.next().ok_or(CliError::MissingValue)?;
                epoch = raw.parse::<u64>().map_err(|_| CliError::InvalidValue)?;
            }
            "--" => {
                let program = iter.next().ok_or(CliError::EmptyClientCommand)?;
                if program.is_empty() {
                    return Err(CliError::EmptyClientCommand);
                }
                let rest: Vec<String> = iter.collect();
                client = Some(ClientLaunch {
                    program,
                    args: rest,
                });
                break;
            }
            _ => return Err(CliError::UnknownArgument),
        }
    }

    if width == 0 || height == 0 || scale == 0 || refresh_mhz == 0 || epoch == 0 {
        return Err(CliError::InvalidValue);
    }
    if WindowSpec::preview(width, height, scale).is_err() {
        return Err(CliError::InvalidValue);
    }
    let stride = width
        .checked_mul(PixelFormat::Xrgb8888.bytes_per_pixel())
        .ok_or(CliError::InvalidValue)?;
    if BufferDesc::new(width, height, stride, PixelFormat::Xrgb8888).is_err() {
        return Err(CliError::InvalidValue);
    }

    let socket = match socket {
        Some(path) => path,
        None => {
            let dir = runtime_dir().ok_or(CliError::MissingRuntimeDir)?;
            default_socket_path(&dir, pid)?
        }
    };

    Ok(CliConfig {
        socket,
        width,
        height,
        scale,
        refresh_mhz,
        format,
        epoch,
        client,
    })
}

fn build_client_args(client: &ClientLaunch, socket: &str) -> Vec<String> {
    let mut argv = Vec::with_capacity(client.args.len() + 2);
    argv.extend(client.args.iter().cloned());
    argv.push("--display".to_owned());
    argv.push(socket.to_owned());
    argv
}

fn spawn_client(client: &ClientLaunch, socket: &str) -> bool {
    let argv = build_client_args(client, socket);
    // Intentionally drop the Child handle without waiting on server exit.
    Command::new(&client.program).args(argv).spawn().is_ok()
}

struct LiveNestedServerHost {
    inner: NestedServerHost<WinitWindowHandle, HostServerTransport, HostStopPort>,
    origin: Instant,
}

impl LiveNestedServerHost {
    fn new(
        inner: NestedServerHost<WinitWindowHandle, HostServerTransport, HostStopPort>,
        origin: Instant,
    ) -> Self {
        Self { inner, origin }
    }

    fn sync_clock(&mut self) {
        let elapsed_ns = u64::try_from(self.origin.elapsed().as_nanos()).unwrap_or(u64::MAX);
        self.inner.advance_now(MonoTime::from_nanos(elapsed_ns));
    }

    fn window_exited(&self) -> bool {
        self.inner
            .displays()
            .iter()
            .any(|disp| disp.window().is_loop_exited())
    }

    fn should_stop(&self) -> bool {
        self.inner.shutdown_requested() || self.window_exited()
    }

    fn shutdown_windows(&mut self) {
        let _ = self.inner.close_windows();
        for disp in self.inner.displays_mut() {
            disp.window_mut().shutdown();
        }
    }
}

impl ServerHost for LiveNestedServerHost {
    type Display = NestedDisplayDevice<WinitWindowHandle>;
    type Input = NestedInputDevice;
    type Transport = HostServerTransport;
    type Stop = HostStopPort;

    fn now(&self) -> MonoTime {
        self.inner.now()
    }

    fn wait(&mut self, deadline: Option<MonoTime>) -> ServerWaitEnd {
        self.sync_clock();
        let _ = self.inner.transport_mut().poll_nonblocking();
        let _ = self.inner.poll_host_events();
        if self.should_stop() || self.inner.has_pending_work() {
            return ServerWaitEnd::Ready;
        }

        let effective_deadline = match (deadline, self.inner.next_display_deadline()) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        let timeout_ns = effective_deadline
            .map(|due| due.as_nanos().saturating_sub(self.inner.now().as_nanos()));
        if timeout_ns != Some(0) {
            let _ = self.inner.transport_mut().poll_with_extra(None, timeout_ns);
        }

        self.sync_clock();
        let _ = self.inner.poll_host_events();
        if self.should_stop() || self.inner.has_pending_work() {
            ServerWaitEnd::Ready
        } else {
            match deadline {
                Some(_) => ServerWaitEnd::Deadline,
                None => ServerWaitEnd::Idle,
            }
        }
    }

    fn displays(&self) -> &[Self::Display] {
        self.inner.displays()
    }

    fn displays_mut(&mut self) -> &mut [Self::Display] {
        self.inner.displays_mut()
    }

    fn inputs(&self) -> &[Self::Input] {
        self.inner.inputs()
    }

    fn inputs_mut(&mut self) -> &mut [Self::Input] {
        self.inner.inputs_mut()
    }

    fn transport(&self) -> &Self::Transport {
        self.inner.transport()
    }

    fn transport_mut(&mut self) -> &mut Self::Transport {
        self.inner.transport_mut()
    }

    fn stop_port(&self) -> &Self::Stop {
        self.inner.stop_port()
    }

    fn stop_port_mut(&mut self) -> &mut Self::Stop {
        self.inner.stop_port_mut()
    }

    fn parts_mut(
        &mut self,
    ) -> HostPartsMut<'_, Self::Display, Self::Input, Self::Transport, Self::Stop> {
        self.inner.parts_mut()
    }
}

fn run_server_thread(cli: CliConfig, handle: WinitWindowHandle) -> ExitCode {
    let Ok(transport) = HostServerTransport::bind(&cli.socket) else {
        handle.shutdown();
        return ExitCode::FAILURE;
    };
    handle.set_wake_handle(transport.wake_handle());

    let Some(dev_epoch) = DeviceEpoch::new(cli.epoch) else {
        handle.shutdown();
        return ExitCode::FAILURE;
    };
    let disp_cfg = NestedDisplayConfig::new(cli.width, cli.height, cli.scale)
        .with_refresh_mhz(cli.refresh_mhz)
        .with_formats(PixelFormatSet::from_format(cli.format))
        .with_epoch(dev_epoch)
        .with_commit_timing(NestedCommitTiming::TimerDriven);

    let stop_port = transport.stop_port();
    let Ok(nested_host) = NestedServerHost::with_config_and_stop_port(
        disp_cfg,
        handle.clone(),
        DEFAULT_STOP_KEY,
        transport,
        stop_port,
    ) else {
        handle.shutdown();
        return ExitCode::FAILURE;
    };

    let mut live_host = LiveNestedServerHost::new(nested_host, Instant::now());

    let mut loop_cfg = ServerLoopConfig::default();
    loop_cfg.base_config.epoch = Epoch::new(cli.epoch);
    loop_cfg.base_config.output_width = cli.width;
    loop_cfg.base_config.output_height = cli.height;

    let policy_table = host_policy_table(loop_cfg.base_config.quotas, DEFAULT_HOST_MAX_PEERS);
    let Ok(mut server_loop) = ServerLoop::new(
        loop_cfg,
        policy_table,
        FullscreenPolicy::new(cli.width, cli.height),
        &mut live_host,
    ) else {
        live_host.shutdown_windows();
        return ExitCode::FAILURE;
    };

    if let Some(client) = &cli.client
        && !spawn_client(client, &cli.socket)
    {
        live_host.shutdown_windows();
        return ExitCode::FAILURE;
    }

    loop {
        live_host.sync_clock();
        let _ = live_host.inner.transport_mut().poll_nonblocking();
        let _ = live_host.inner.poll_host_events();
        if live_host.should_stop() {
            break;
        }

        let report = server_loop.step_round(&mut live_host);
        live_host.inner.transport_mut().flush_all();
        if live_host.should_stop() {
            break;
        }

        if !report.did_work {
            let due = server_loop.next_deadline(live_host.now());
            let _ = live_host.wait(due);
        }
    }

    live_host.shutdown_windows();
    ExitCode::SUCCESS
}

fn main() -> ExitCode {
    let Ok(cli) = parse_cli(args().skip(1), runtime_dir_from_env, process_id()) else {
        return ExitCode::FAILURE;
    };

    // Guard unlinks `<socket>` and `<socket>.shell` on drop after server thread
    // exit; clear any stale socket pair before binding.
    let _socket_guard = SocketGuard::new(cli.socket.clone());
    unlink_socket_pair(&cli.socket);

    match run_winit_session(move |handle| run_server_thread(cli, handle)) {
        Ok(code) => code,
        Err(_) => ExitCode::FAILURE,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vec_args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn defaults_and_trailing_slash_normalization() {
        let cfg = parse_cli(vec_args(&[]), || Some("/run/user/1000/".to_owned()), 4242).unwrap();
        assert_eq!(cfg.socket, "/run/user/1000/kosmo-display-4242.sock");
        assert_eq!(cfg.width, DEFAULT_WIDTH);
        assert_eq!(cfg.height, DEFAULT_HEIGHT);
        assert_eq!(cfg.scale, 1);
        assert_eq!(cfg.refresh_mhz, DEFAULT_REFRESH_MHZ);
        assert_eq!(cfg.format, PixelFormat::Xrgb8888);
        assert_eq!(cfg.epoch, 1);
        assert_eq!(cfg.client, None);

        let root_cfg = parse_cli(vec_args(&[]), || Some("/".to_owned()), 7).unwrap();
        assert_eq!(root_cfg.socket, "/kosmo-display-7.sock");

        let multi_slash = parse_cli(
            vec_args(&[]),
            || Some("/var/folders/ab/T///".to_owned()),
            99,
        )
        .unwrap();
        assert_eq!(
            multi_slash.socket,
            "/var/folders/ab/T/kosmo-display-99.sock"
        );
    }

    #[test]
    fn parses_all_flags_formats_and_client_command() {
        let cfg = parse_cli(
            vec_args(&[
                "--socket",
                "/tmp/custom.sock",
                "--width",
                "640",
                "--height",
                "360",
                "--scale",
                "2",
                "--refresh-mhz",
                "30000",
                "--format",
                "rgb565",
                "--epoch",
                "5",
                "--",
                "kosmo",
                "calc",
                "--width",
                "123",
            ]),
            || None,
            1,
        )
        .unwrap();
        assert_eq!(cfg.socket, "/tmp/custom.sock");
        assert_eq!(cfg.width, 640);
        assert_eq!(cfg.height, 360);
        assert_eq!(cfg.scale, 2);
        assert_eq!(cfg.refresh_mhz, 30_000);
        assert_eq!(cfg.format, PixelFormat::Rgb565);
        assert_eq!(cfg.epoch, 5);
        let client = cfg.client.as_ref().unwrap();
        assert_eq!(client.program, "kosmo");
        assert_eq!(client.args, vec_args(&["calc", "--width", "123"]));
        assert_eq!(
            build_client_args(client, &cfg.socket),
            vec_args(&["calc", "--width", "123", "--display", "/tmp/custom.sock"])
        );

        // Verify all four supported pixel formats (including case-insensitive spelling).
        for (raw, expected) in [
            ("xrgb8888", PixelFormat::Xrgb8888),
            ("Xrgb8888", PixelFormat::Xrgb8888),
            ("rgba8-premul", PixelFormat::Rgba8Premul),
            ("rgb565", PixelFormat::Rgb565),
            ("argb8888-premul", PixelFormat::Argb8888Premul),
        ] {
            let parsed = parse_cli(
                vec_args(&["--socket", "/a.sock", "--format", raw]),
                || None,
                1,
            )
            .unwrap();
            assert_eq!(parsed.format, expected);
        }
    }

    #[test]
    fn rejects_invalid_flags_values_overflows_and_missing_env() {
        // Missing or empty runtime dir when --socket is omitted.
        assert_eq!(
            parse_cli(vec_args(&[]), || None, 1),
            Err(CliError::MissingRuntimeDir)
        );
        assert_eq!(
            parse_cli(vec_args(&[]), || Some(String::new()), 1),
            Err(CliError::MissingRuntimeDir)
        );

        // Zero dimensions / scale / refresh / epoch.
        for args in [
            vec_args(&["--socket", "/a.sock", "--width", "0"]),
            vec_args(&["--socket", "/a.sock", "--height", "0"]),
            vec_args(&["--socket", "/a.sock", "--scale", "0"]),
            vec_args(&["--socket", "/a.sock", "--refresh-mhz", "0"]),
            vec_args(&["--socket", "/a.sock", "--epoch", "0"]),
            vec_args(&["--socket", ""]),
            vec_args(&["--socket", "/a.sock", "--format", "bgr888"]),
            vec_args(&[
                "--socket",
                "/a.sock",
                "--width",
                "4294967295",
                "--scale",
                "2",
            ]),
            vec_args(&[
                "--socket",
                "/a.sock",
                "--height",
                "4294967295",
                "--scale",
                "2",
            ]),
            vec_args(&["--socket", "/a.sock", "--width", "9000"]),
        ] {
            assert_eq!(parse_cli(args, || None, 1), Err(CliError::InvalidValue));
        }

        // Missing flag values.
        for flag in [
            "--socket",
            "--width",
            "--height",
            "--scale",
            "--refresh-mhz",
            "--format",
            "--epoch",
        ] {
            assert_eq!(
                parse_cli(vec_args(&[flag]), || Some("/run/user/1000".to_owned()), 1),
                Err(CliError::MissingValue)
            );
        }

        // Unknown flags and unexpected positional args.
        assert_eq!(
            parse_cli(
                vec_args(&["--bogus"]),
                || Some("/run/user/1000".to_owned()),
                1
            ),
            Err(CliError::UnknownArgument)
        );
        assert_eq!(
            parse_cli(
                vec_args(&["positional"]),
                || Some("/run/user/1000".to_owned()),
                1
            ),
            Err(CliError::UnknownArgument)
        );

        // Empty client command after `--`.
        assert_eq!(
            parse_cli(vec_args(&["--socket", "/a.sock", "--"]), || None, 1),
            Err(CliError::EmptyClientCommand)
        );
        assert_eq!(
            parse_cli(vec_args(&["--socket", "/a.sock", "--", ""]), || None, 1),
            Err(CliError::EmptyClientCommand)
        );
    }
}
