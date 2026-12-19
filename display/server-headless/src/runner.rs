//! Deterministic headless server runner exposing the four virtual-clock
//! driver commands: `inject_record`, `advance_time`, `run_until_idle`, and
//! `pixel_digest`.

use kosmo_server::{
    DEFAULT_STOP_KEY, OutputId, PeerId, PolicyTable, RoundReport, ServerHost, ServerLoop,
    ServerLoopConfig, ServerLoopError, SessionTransport, WindowPolicy,
};
use kosmo_types::{Epoch, InputRecord, MonoTime};
use kosmo_wm::FullscreenPolicy;

use crate::host::{
    DisplayDeviceConfig, HeadlessDisplayDevice, HeadlessInputDevice, HeadlessServerHost,
};
use crate::host_transport::HostServerHost;
use crate::pixels::PixelDigest;

/// Default maximum rounds executed per [`ServerRunner::run_until_idle`] call.
pub const DEFAULT_RUN_UNTIL_IDLE_MAX_ROUNDS: usize = 10_000;

/// Virtual-clock extension for headless [`ServerHost`] implementations driven
/// by [`ServerRunner`].
pub trait VirtualClockHost: ServerHost {
    /// Monotonically advances the host's virtual clock to `target`.
    fn advance_now(&mut self, target: MonoTime);
}

impl VirtualClockHost for HeadlessServerHost {
    fn advance_now(&mut self, target: MonoTime) {
        HeadlessServerHost::advance_now(self, target);
    }
}

impl VirtualClockHost for HostServerHost {
    fn advance_now(&mut self, target: MonoTime) {
        HostServerHost::advance_now(self, target);
    }
}

/// Deterministic headless runner wrapping a [`ServerHost`] and [`ServerLoop`].
pub struct ServerRunner<P: WindowPolicy, H: ServerHost = HeadlessServerHost> {
    host: H,
    server_loop: ServerLoop<P, <H::Transport as SessionTransport>::Memory>,
    max_rounds_per_idle: usize,
}

impl ServerRunner<FullscreenPolicy, HeadlessServerHost> {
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

impl<P: WindowPolicy> ServerRunner<P, HeadlessServerHost> {
    /// Builds a [`ServerRunner`] from explicit server loop config, policy table,
    /// window policy, and headless host.
    pub fn new(
        config: ServerLoopConfig,
        policy_table: PolicyTable,
        policy: P,
        host: HeadlessServerHost,
    ) -> Result<Self, ServerLoopError> {
        Self::with_host(config, policy_table, policy, host)
    }
}

impl<P: WindowPolicy, H: ServerHost> ServerRunner<P, H> {
    /// Builds a [`ServerRunner`] over any [`ServerHost`] implementation.
    pub fn with_host(
        config: ServerLoopConfig,
        policy_table: PolicyTable,
        policy: P,
        mut host: H,
    ) -> Result<Self, ServerLoopError> {
        let server_loop = ServerLoop::new(config, policy_table, policy, &mut host)?;
        Ok(Self {
            host,
            server_loop,
            max_rounds_per_idle: DEFAULT_RUN_UNTIL_IDLE_MAX_ROUNDS,
        })
    }

    /// Returns the current clock timestamp.
    pub fn now(&self) -> MonoTime {
        self.host.now()
    }

    /// Read-only access to the underlying [`ServerHost`].
    pub const fn host(&self) -> &H {
        &self.host
    }

    /// Mutable access to the underlying [`ServerHost`].
    pub const fn host_mut(&mut self) -> &mut H {
        &mut self.host
    }

    /// Read-only access to the underlying [`ServerLoop`].
    pub const fn server_loop(&self) -> &ServerLoop<P, <H::Transport as SessionTransport>::Memory> {
        &self.server_loop
    }

    /// Mutable access to the underlying [`ServerLoop`].
    pub const fn server_loop_mut(
        &mut self,
    ) -> &mut ServerLoop<P, <H::Transport as SessionTransport>::Memory> {
        &mut self.server_loop
    }

    /// Executes a single 4-priority round of the server event loop.
    pub fn step_round(&mut self) -> RoundReport {
        self.server_loop.step_round(&mut self.host)
    }

    /// Command 3: runs [`ServerLoop::step_round`] until priorities 0–3 are idle,
    /// no timers are expired at `now`, and no device commit remains pending.
    pub fn run_until_idle(&mut self) -> usize {
        #[cfg(feature = "call-probes")]
        kosmo_server::probe!("kosmo-server-headless::run_until_idle");
        self.server_loop
            .run_until_idle(&mut self.host, self.max_rounds_per_idle)
    }

    /// Optionally enqueues a `Session.Ping` stamped at the current clock for `peer`,
    /// flushes outbound frames for that peer, and returns `(sent, pending_count, oldest_age_ns)`.
    pub fn ping_session(&mut self, peer: PeerId, send: bool) -> Option<(bool, usize, u64)> {
        let now = self.host.now();
        self.server_loop.ping_peer(peer, now, send, &mut self.host)
    }

    /// Broadcasts a reserved `Session.Lost(epoch)` event to all open v2+
    /// sessions and flushes their outbound frames, returning the notified count.
    pub fn broadcast_session_lost(&mut self, epoch: Epoch) -> usize {
        self.server_loop
            .broadcast_session_lost(epoch, &mut self.host)
    }
}

impl<P: WindowPolicy, H> ServerRunner<P, H>
where
    H: VirtualClockHost<Display = HeadlessDisplayDevice, Input = HeadlessInputDevice>,
{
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
        self.run_until_idle();
        loop {
            let now = self.host.now();
            let Some(due) = self.server_loop.next_deadline(now) else {
                break;
            };
            if due > target {
                break;
            }
            if due <= now {
                self.run_until_idle();
                if self
                    .server_loop
                    .next_deadline(self.host.now())
                    .is_some_and(|next| next <= self.host.now())
                {
                    break;
                }
                continue;
            }
            self.host.advance_now(due);
            self.run_until_idle();
        }
        self.host.advance_now(target);
        self.run_until_idle();
    }

    fn read_output_buffer(
        &self,
        display_idx: usize,
        output: OutputId,
    ) -> Option<(kosmo_types::BufferDesc, Vec<u8>)> {
        if display_idx == 0 {
            if let Some((dev_disp_idx, dev_output_id)) =
                self.server_loop.device_backing_for_logical_output(output.0)
            {
                let disp = self.host.displays().get(dev_disp_idx)?;
                let (desc, bytes) = disp.committed_scanout_desc_and_bytes(dev_output_id)?;
                return Some((desc, bytes.to_vec()));
            }
            return self.server_loop.read_back_output(output.0);
        }
        let disp = self.host.displays().get(display_idx)?;
        let (desc, bytes) = disp.committed_scanout_desc_and_bytes(output)?;
        Some((desc, bytes.to_vec()))
    }

    fn strip_digest_from_buffer(
        desc: kosmo_types::BufferDesc,
        bytes: &[u8],
        rows: u32,
    ) -> Option<PixelDigest> {
        if rows == 0 || rows > desc.height() {
            return None;
        }
        let strip_desc =
            kosmo_types::BufferDesc::new(desc.width(), rows, desc.stride(), desc.format()).ok()?;
        let len = (rows as usize).checked_mul(desc.stride() as usize)?;
        PixelDigest::of(strip_desc, bytes.get(..len)?)
    }

    /// Command 4: computes the canonical [`PixelDigest`] for logical output
    /// `output` (resolving via [`ServerLoop`] when `display_idx == 0` so
    /// device-backed and server-hosted virtual logical outputs stay strictly
    /// separated by server-global logical output ID).
    pub fn pixel_digest(&self, display_idx: usize, output: OutputId) -> Option<PixelDigest> {
        let (desc, bytes) = self.read_output_buffer(display_idx, output)?;
        PixelDigest::of(desc, &bytes)
    }

    /// Computes the canonical [`PixelDigest`] over the top `rows` scanlines of
    /// `(display_idx, output)` (used by headless VM tests to verify the reserved
    /// trusted presentation strip independently of application content),
    /// resolving by server-global logical output ID when `display_idx == 0`.
    pub fn strip_pixel_digest(
        &self,
        display_idx: usize,
        output: OutputId,
        rows: u32,
    ) -> Option<PixelDigest> {
        let (desc, bytes) = self.read_output_buffer(display_idx, output)?;
        Self::strip_digest_from_buffer(desc, &bytes, rows)
    }
}

#[cfg(test)]
mod tests {
    use kosmo_proto::{
        Direction, Event, InterfaceId, MAX_FRAME, Message, ObjectId, PROTOCOL_MAJOR, Request,
        SessionRole, decode_with_interface, encode_message,
    };
    use kosmo_server::{
        ConnId, DEFAULT_LONG_PRESS_THRESHOLD_NS, DEFAULT_REPEAT_DELAY_NS,
        DEFAULT_REPEAT_INTERVAL_NS, KeyEntry, Keymap, LayerMask, PeerId, TimingKind,
        host_us_keymap,
    };
    use kosmo_types::{HidUsage, KeyAction, KeyMeaning, KeyState, NamedKey, RecordBody};

    use super::*;

    fn encode_req(object: ObjectId, req: Request) -> Vec<u8> {
        let mut buf = [0_u8; MAX_FRAME];
        let len = encode_message(object, &Message::Request(req), &mut buf).unwrap();
        buf[..len].to_vec()
    }

    fn oid(raw: u32) -> ObjectId {
        ObjectId::new(raw).unwrap()
    }

    fn setup_keyboard_runner(
        long_press_usage: HidUsage,
    ) -> (ServerRunner<FullscreenPolicy>, ConnId) {
        let mut entries = host_us_keymap().entries().to_vec();
        for pc_shift in [false, true] {
            entries.push(KeyEntry {
                usage: long_press_usage,
                layers: LayerMask::EMPTY,
                pc_shift,
                meaning: Some(KeyMeaning::Named(NamedKey::EXECUTE)),
                timing: TimingKind::LongPress,
            });
        }
        let keymap = Keymap::new(vec![], entries, true).unwrap();
        let cfg = ServerLoopConfig {
            keymap,
            ..ServerLoopConfig::default()
        };
        let pt = PolicyTable::new(cfg.base_config.quotas).with_peer(
            PeerId(1),
            SessionRole::APPLICATION,
            None,
        );
        let host = HeadlessServerHost::with_display_config(
            DisplayDeviceConfig::new(64, 48),
            DEFAULT_STOP_KEY,
        );
        let mut runner = ServerRunner::new(cfg, pt, FullscreenPolicy::new(64, 48), host).unwrap();
        let conn = runner.host_mut().transport_mut().connect_client(PeerId(1));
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
            runner
                .host_mut()
                .transport_mut()
                .client_send_call(conn, &frame, None)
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
        (runner, conn)
    }

    fn collect_keyboard_events(
        runner: &mut ServerRunner<FullscreenPolicy>,
        conn: ConnId,
    ) -> Vec<(HidUsage, KeyAction, u64)> {
        let mut events = Vec::new();
        while let Some(ev) = runner.host_mut().transport_mut().client_recv_event(conn) {
            if let Ok((_, Message::Event(Event::KeyboardKey { event, .. }))) =
                decode_with_interface(&ev, InterfaceId::Keyboard, 1, Direction::Event)
            {
                events.push((event.usage, event.action, event.time.as_nanos()));
            }
        }
        events
    }

    #[test]
    fn advance_time_fires_expired_and_intermediate_timers_in_order() {
        let long_press_usage = HidUsage::new(0x07, 0x3D);
        let repeat_usage = HidUsage::new(0x07, 0x04);
        let (mut runner, conn) = setup_keyboard_runner(long_press_usage);

        // Press long-press key at 10ms (fires at 10ms + 600ms = 610ms) and repeatable key
        // at 200ms (repeats at 200ms + 500ms = 700ms and 733ms).
        let t_lp = 10_000_000_u64;
        let t_rep = 200_000_000_u64;
        runner.inject_record(
            0,
            InputRecord {
                time: MonoTime::from_nanos(t_lp),
                body: RecordBody::Key {
                    usage: long_press_usage,
                    state: KeyState::Press,
                },
            },
        );
        runner.inject_record(
            0,
            InputRecord {
                time: MonoTime::from_nanos(t_lp),
                body: RecordBody::PacketEnd,
            },
        );
        runner.inject_record(
            0,
            InputRecord {
                time: MonoTime::from_nanos(t_rep),
                body: RecordBody::Key {
                    usage: repeat_usage,
                    state: KeyState::Press,
                },
            },
        );
        runner.inject_record(
            0,
            InputRecord {
                time: MonoTime::from_nanos(t_rep),
                body: RecordBody::PacketEnd,
            },
        );
        runner.run_until_idle();
        let initial = collect_keyboard_events(&mut runner, conn);
        assert_eq!(
            initial,
            vec![
                (long_press_usage, KeyAction::Press, t_lp),
                (repeat_usage, KeyAction::Press, t_rep),
            ]
        );

        // Move host clock to 650ms so the 610ms long-press deadline is already expired at `now`,
        // while 700ms and 733ms repeat deadlines remain in `(now, 750ms]`.
        let now_past_lp = t_lp + DEFAULT_LONG_PRESS_THRESHOLD_NS + 40_000_000;
        let target = t_rep + DEFAULT_REPEAT_DELAY_NS + DEFAULT_REPEAT_INTERVAL_NS + 17_000_000;
        runner
            .host_mut()
            .advance_now(MonoTime::from_nanos(now_past_lp));

        runner.advance_time(MonoTime::from_nanos(target));
        let fired = collect_keyboard_events(&mut runner, conn);
        assert_eq!(
            fired,
            vec![
                (
                    long_press_usage,
                    KeyAction::LongPress,
                    t_lp + DEFAULT_LONG_PRESS_THRESHOLD_NS
                ),
                (
                    repeat_usage,
                    KeyAction::Repeat,
                    t_rep + DEFAULT_REPEAT_DELAY_NS
                ),
                (
                    repeat_usage,
                    KeyAction::Repeat,
                    t_rep + DEFAULT_REPEAT_DELAY_NS + DEFAULT_REPEAT_INTERVAL_NS
                ),
            ]
        );
    }

    #[test]
    fn advance_time_drains_unpolled_records_at_now_before_deadline_loop() {
        let long_press_usage = HidUsage::new(0x07, 0x3D);
        let repeat_usage = HidUsage::new(0x07, 0x04);
        let (mut runner, conn) = setup_keyboard_runner(long_press_usage);

        let t_lp = 10_000_000_u64;
        let t_rep = 200_000_000_u64;
        let now_past_lp = t_lp + DEFAULT_LONG_PRESS_THRESHOLD_NS + 40_000_000;
        let target = t_rep + DEFAULT_REPEAT_DELAY_NS + DEFAULT_REPEAT_INTERVAL_NS + 17_000_000;
        runner
            .host_mut()
            .advance_now(MonoTime::from_nanos(now_past_lp));

        // Inject records at `now = 650ms` without calling `run_until_idle()` beforehand.
        runner.inject_record(
            0,
            InputRecord {
                time: MonoTime::from_nanos(t_lp),
                body: RecordBody::Key {
                    usage: long_press_usage,
                    state: KeyState::Press,
                },
            },
        );
        runner.inject_record(
            0,
            InputRecord {
                time: MonoTime::from_nanos(t_lp),
                body: RecordBody::PacketEnd,
            },
        );
        runner.inject_record(
            0,
            InputRecord {
                time: MonoTime::from_nanos(t_rep),
                body: RecordBody::Key {
                    usage: repeat_usage,
                    state: KeyState::Press,
                },
            },
        );
        runner.inject_record(
            0,
            InputRecord {
                time: MonoTime::from_nanos(t_rep),
                body: RecordBody::PacketEnd,
            },
        );

        runner.advance_time(MonoTime::from_nanos(target));
        let fired = collect_keyboard_events(&mut runner, conn);
        assert_eq!(
            fired,
            vec![
                (long_press_usage, KeyAction::Press, t_lp),
                (repeat_usage, KeyAction::Press, t_rep),
                (
                    long_press_usage,
                    KeyAction::LongPress,
                    t_lp + DEFAULT_LONG_PRESS_THRESHOLD_NS
                ),
                (
                    repeat_usage,
                    KeyAction::Repeat,
                    t_rep + DEFAULT_REPEAT_DELAY_NS
                ),
                (
                    repeat_usage,
                    KeyAction::Repeat,
                    t_rep + DEFAULT_REPEAT_DELAY_NS + DEFAULT_REPEAT_INTERVAL_NS
                ),
            ]
        );
    }
}
