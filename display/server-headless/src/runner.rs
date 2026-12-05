//! Deterministic headless server runner exposing the four virtual-clock
//! driver commands: `inject_record`, `advance_time`, `run_until_idle`, and
//! `pixel_digest`.

use kosmo_server::{
    DEFAULT_STOP_KEY, OutputId, PolicyTable, RoundReport, ServerHost, ServerLoop, ServerLoopConfig,
    ServerLoopError, WindowPolicy,
};
use kosmo_types::{InputRecord, MonoTime};

use crate::host::{DisplayDeviceConfig, HeadlessMemory, HeadlessServerHost};
use crate::pixels::PixelDigest;
use crate::policy::FullscreenPolicy;

/// Default maximum rounds executed per [`ServerRunner::run_until_idle`] call.
pub const DEFAULT_RUN_UNTIL_IDLE_MAX_ROUNDS: usize = 10_000;

/// Deterministic headless runner wrapping [`HeadlessServerHost`] and
/// [`ServerLoop`].
pub struct ServerRunner<P: WindowPolicy> {
    host: HeadlessServerHost,
    server_loop: ServerLoop<P, HeadlessMemory>,
    max_rounds_per_idle: usize,
}

impl ServerRunner<FullscreenPolicy> {
    /// Builds a [`ServerRunner`] with a single `width x height` output,
    /// [`FullscreenPolicy`], and [`DisplayDeviceConfig::new`].
    pub fn with_fullscreen(
        width: u32,
        height: u32,
        policy_table: PolicyTable,
    ) -> Result<Self, ServerLoopError> {
        let host = HeadlessServerHost::with_display_config(
            DisplayDeviceConfig::new(width, height),
            DEFAULT_STOP_KEY,
        );
        Self::new(
            ServerLoopConfig::default(),
            policy_table,
            FullscreenPolicy::new(width, height),
            host,
        )
    }
}

impl<P: WindowPolicy> ServerRunner<P> {
    /// Builds a [`ServerRunner`] from explicit server loop config, policy table,
    /// window policy, and headless host.
    pub fn new(
        config: ServerLoopConfig,
        policy_table: PolicyTable,
        policy: P,
        mut host: HeadlessServerHost,
    ) -> Result<Self, ServerLoopError> {
        let server_loop = ServerLoop::new(config, policy_table, policy, &mut host)?;
        Ok(Self {
            host,
            server_loop,
            max_rounds_per_idle: DEFAULT_RUN_UNTIL_IDLE_MAX_ROUNDS,
        })
    }

    /// Returns the current virtual clock timestamp.
    pub fn now(&self) -> MonoTime {
        self.host.now()
    }

    /// Read-only access to the underlying [`HeadlessServerHost`].
    pub const fn host(&self) -> &HeadlessServerHost {
        &self.host
    }

    /// Mutable access to the underlying [`HeadlessServerHost`].
    pub const fn host_mut(&mut self) -> &mut HeadlessServerHost {
        &mut self.host
    }

    /// Read-only access to the underlying [`ServerLoop`].
    pub const fn server_loop(&self) -> &ServerLoop<P, HeadlessMemory> {
        &self.server_loop
    }

    /// Mutable access to the underlying [`ServerLoop`].
    pub const fn server_loop_mut(&mut self) -> &mut ServerLoop<P, HeadlessMemory> {
        &mut self.server_loop
    }

    /// Executes a single 4-priority round of the server event loop.
    pub fn step_round(&mut self) -> RoundReport {
        self.server_loop.step_round(&mut self.host)
    }

    /// Command 1: injects a raw [`InputRecord`] into input device `instance`.
    pub fn inject_record(&mut self, instance: usize, record: InputRecord) {
        if let Some(input) = self.host.inputs_mut().get_mut(instance) {
            input.inject_record(record);
        }
    }

    /// Command 2: advances the virtual clock monotonically to `target`, stepping
    /// through each scheduled repeat/long-press/frame deadline `<= target` in
    /// chronological order before draining idle at `target`.
    pub fn advance_time(&mut self, target: MonoTime) {
        if target <= self.host.now() {
            return;
        }
        loop {
            let now = self.host.now();
            let Some(due) = self.server_loop.next_deadline(now) else {
                break;
            };
            if due > target {
                break;
            }
            self.host.advance_now(due);
            self.run_until_idle();
            if due <= now {
                break;
            }
        }
        self.host.advance_now(target);
        self.run_until_idle();
    }

    /// Command 3: runs [`ServerLoop::step_round`] until priorities 0–3 are idle,
    /// no timers are expired at `now`, and no device commit remains pending.
    pub fn run_until_idle(&mut self) -> usize {
        self.server_loop
            .run_until_idle(&mut self.host, self.max_rounds_per_idle)
    }

    /// Command 4: computes the canonical [`PixelDigest`] from the currently active
    /// committed scanout buffer on `(display_idx, output)`.
    pub fn pixel_digest(&self, display_idx: usize, output: OutputId) -> Option<PixelDigest> {
        let disp = self.host.displays().get(display_idx)?;
        let (desc, bytes) = disp.committed_scanout_desc_and_bytes(output)?;
        PixelDigest::of(desc, bytes)
    }
}
