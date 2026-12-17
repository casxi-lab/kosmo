//! Deterministic client reconnect loop with exponential backoff, restart
//! limits, strictly advancing epoch enforcement, and non-regressing object IDs.
//!
//! Connection creation is supplied via an external factory closure
//! `FnMut() -> Result<T, TransportError>` so [`ClientTransport`] stays
//! unchanged. Time and wait behavior are injected so tests run strictly on a
//! virtual clock without wall-clock sleeps.

#![forbid(unsafe_code)]

use kosmo_proto::CLIENT_ID_MAX;
use kosmo_proto::CLIENT_ID_MIN;
use kosmo_types::{Epoch, MonoTime};

use crate::session::{ClientError, ClientSession};
use crate::transport::{ClientTransport, TransportError};

/// Default initial backoff delay before the first retry (`10 ms`).
pub const DEFAULT_INITIAL_BACKOFF_NS: u64 = 10_000_000;

/// Default backoff ceiling per retry (`160 ms`).
pub const DEFAULT_MAX_BACKOFF_NS: u64 = 160_000_000;

/// Default maximum connection attempts per reconnect sequence (`1` immediate
/// attempt plus `5` backed-off retries: `10 + 20 + 40 + 80 + 160 = 310 ms`,
/// keeping retry backoff delays below `400 ms` when the server does not restart).
///
/// Note: [`DEFAULT_HANDSHAKE_TIMEOUT_NS`] (`2 s` per attempt) is separate from
/// backoff wait; if a peer accepts connections without replying, worst-case
/// total elapsed time across all `6` attempts is `6 * 2 s + 310 ms = 12.31 s`.
pub const DEFAULT_MAX_ATTEMPTS: u32 = 6;

/// Default lifetime-cumulative server restarts tolerated by a [`ReconnectLoop`].
///
/// The counter never resets automatically across steady-state uptime; once
/// `max_restarts` recoveries have occurred, subsequent reconnect attempts fail
/// immediately with [`ReconnectError::RestartLimitExceeded`].
pub const DEFAULT_MAX_RESTARTS: u32 = 8;

/// Default per-attempt handshake deadline (`2 s`).
///
/// Handshake deadlines are computed relative to the injected `now` clock and
/// enforced by the transport's own clock; both clocks must refer to the same
/// monotonic time source.
pub const DEFAULT_HANDSHAKE_TIMEOUT_NS: u64 = 2_000_000_000;

/// Policy governing deterministic exponential backoff and lifetime-cumulative
/// restart bounds for [`ReconnectLoop`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReconnectPolicy {
    /// Delay in nanoseconds before retry #1 (after attempt #1 fails).
    pub initial_backoff_ns: u64,
    /// Upper bound in nanoseconds on any single retry delay.
    pub max_backoff_ns: u64,
    /// Maximum attempts performed during a single [`ReconnectLoop::reconnect_from`] call.
    pub max_attempts: u32,
    /// Maximum lifetime-cumulative successful server-restart recoveries permitted
    /// over the loop lifetime (never auto-reset).
    pub max_restarts: u32,
    /// Optional relative deadline in nanoseconds for each `Session.Hello` handshake
    /// (evaluated against the shared monotonic clock of `now` and the transport).
    pub handshake_timeout_ns: Option<u64>,
}

impl ReconnectPolicy {
    /// Host default policy whose cumulative retry backoff sum (`310 ms`) stays
    /// strictly within `400 ms` (separate from per-attempt `handshake_timeout_ns`).
    pub const fn host_default() -> Self {
        Self {
            initial_backoff_ns: DEFAULT_INITIAL_BACKOFF_NS,
            max_backoff_ns: DEFAULT_MAX_BACKOFF_NS,
            max_attempts: DEFAULT_MAX_ATTEMPTS,
            max_restarts: DEFAULT_MAX_RESTARTS,
            handshake_timeout_ns: Some(DEFAULT_HANDSHAKE_TIMEOUT_NS),
        }
    }

    /// Computes the saturating exponential backoff delay in nanoseconds for
    /// 0-based `retry_index`: `min(initial_backoff_ns * 2^retry_index, max_backoff_ns)`.
    ///
    /// Never overflows for any `retry_index: u32` or `initial_backoff_ns: u64`.
    pub const fn backoff_for_retry(&self, retry_index: u32) -> u64 {
        if self.initial_backoff_ns == 0 || self.max_backoff_ns == 0 {
            return 0;
        }
        let multiplier = match 1_u64.checked_shl(retry_index) {
            Some(m) => m,
            None => return self.max_backoff_ns,
        };
        let scaled = match self.initial_backoff_ns.checked_mul(multiplier) {
            Some(v) => v,
            None => return self.max_backoff_ns,
        };
        if scaled > self.max_backoff_ns {
            self.max_backoff_ns
        } else {
            scaled
        }
    }

    /// Total cumulative backoff wait in nanoseconds across all retries if every
    /// attempt in a single reconnect sequence fails.
    pub const fn max_total_backoff_ns(&self) -> u64 {
        if self.max_attempts <= 1 {
            return 0;
        }
        let retries = self.max_attempts - 1;
        let mut total = 0_u64;
        let mut idx = 0_u32;
        while idx < retries {
            total = total.saturating_add(self.backoff_for_retry(idx));
            idx += 1;
        }
        total
    }
}

impl Default for ReconnectPolicy {
    fn default() -> Self {
        Self::host_default()
    }
}

/// Failure observed during a single reconnect attempt.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReconnectAttemptError {
    /// Connector factory failed to open a transport.
    Transport(TransportError),
    /// `Session.Hello` handshake or epoch advancement check failed.
    Handshake(ClientError),
    /// Policy configured `max_attempts == 0`.
    NoAttemptsAllowed,
}

/// Terminal error returned when [`ReconnectLoop::reconnect_from`] gives up.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReconnectError {
    /// Reached `max_attempts` without establishing a valid newer-epoch session.
    AttemptsExhausted {
        /// Number of attempts executed.
        attempts: u32,
        /// Configured attempt ceiling.
        max_attempts: u32,
        /// Error observed on the final attempt.
        last_error: ReconnectAttemptError,
    },
    /// Already performed `max_restarts` recoveries; refusing further reconnects
    /// without invoking the connector factory.
    RestartLimitExceeded {
        /// Completed restarts so far.
        restarts: u32,
        /// Configured restart ceiling.
        max_restarts: u32,
    },
    /// Client object identifier space (`CLIENT_ID_MIN..=CLIENT_ID_MAX`) is
    /// exhausted; refusing further reconnects immediately without invoking the
    /// connector factory or backoff wait.
    IdSpaceExhausted {
        /// Monotonic identifier watermark that exceeded `CLIENT_ID_MAX`.
        next_id: u32,
    },
}

/// Result returned when [`ReconnectLoop::reconnect_from`] establishes a fresh session
/// on a strictly newer server epoch.
pub struct ReconnectOutcome<T: ClientTransport> {
    /// Freshly connected [`ClientSession`] with reset `ObjectTable`, `queued_sent == 0`,
    /// `commit_seq == 1`, and non-regressing `next_id`.
    pub session: ClientSession<T>,
    /// Epoch of the lost session before recovery.
    pub old_epoch: Epoch,
    /// Strictly newer epoch advertised by the restarted server.
    pub new_epoch: Epoch,
    /// 1-based attempt count that succeeded (`1..=policy.max_attempts`).
    pub attempts: u32,
    /// Total completed restarts including this recovery (`1..=policy.max_restarts`).
    pub restart_count: u32,
    /// Elapsed time measured by the injected [`MonoTime`] clock across this recovery.
    pub elapsed_ns: u64,
}

/// Stateful client reconnect controller carrying forward epoch watermarks,
/// non-regressing client object identifiers, and restart accounting outside
/// [`ClientTransport`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReconnectLoop {
    policy: ReconnectPolicy,
    requested_session_version: u32,
    current_epoch: Epoch,
    next_id: u32,
    restarts: u32,
}

impl ReconnectLoop {
    /// Constructs a [`ReconnectLoop`] from explicit initial state.
    pub const fn new(
        current_epoch: Epoch,
        requested_session_version: u32,
        next_id: u32,
        policy: ReconnectPolicy,
    ) -> Self {
        let clamped_next_id = if next_id < CLIENT_ID_MIN {
            CLIENT_ID_MIN
        } else {
            next_id
        };
        Self {
            policy,
            requested_session_version,
            current_epoch,
            next_id: clamped_next_id,
            restarts: 0,
        }
    }

    /// Constructs a [`ReconnectLoop`] seeded from an established [`ClientSession`].
    pub const fn from_session<T: ClientTransport>(
        session: &ClientSession<T>,
        policy: ReconnectPolicy,
    ) -> Self {
        Self::new(
            session.welcome().epoch,
            session.welcome().session_version,
            session.next_id(),
            policy,
        )
    }

    /// Configured reconnect policy.
    pub const fn policy(&self) -> ReconnectPolicy {
        self.policy
    }

    /// Replaces the reconnect policy while preserving `current_epoch`,
    /// `next_id` watermark, and cumulative `restart_count`.
    pub fn set_policy(&mut self, policy: ReconnectPolicy) {
        self.policy = policy;
    }

    /// Requested `Session` version carried into reconnect `Hello` handshakes.
    pub const fn requested_session_version(&self) -> u32 {
        self.requested_session_version
    }

    /// Most recently established non-zero display epoch.
    pub const fn current_epoch(&self) -> Epoch {
        self.current_epoch
    }

    /// Next client object identifier to preserve across reconnects (`>= CLIENT_ID_MIN`).
    pub const fn next_id(&self) -> u32 {
        self.next_id
    }

    /// Number of successful restart recoveries completed so far.
    pub const fn restart_count(&self) -> u32 {
        self.restarts
    }

    /// Advances the tracked `next_id` watermark and epoch from `session` so
    /// newly allocated handles in a subsequent reconnect never alias prior IDs.
    pub fn sync_from_session<T: ClientTransport>(&mut self, session: &ClientSession<T>) {
        if session.next_id() > self.next_id {
            self.next_id = session.next_id();
        }
        if session.welcome().epoch.get() > self.current_epoch.get() {
            self.current_epoch = session.welcome().epoch;
        }
    }

    /// Synchronizes `next_id` and `current_epoch` from `lost_session` and runs
    /// the deterministic reconnect handshake loop using the external `connector`
    /// factory, injected monotonic clock `now`, and injected backoff waiter
    /// `wait(delay_ns)`.
    ///
    /// Requiring `lost_session` guarantees that client object identifiers
    /// allocated after loop construction are always carried forward and never
    /// regress across epochs. The injected `now` clock must share the same time
    /// source as the transport created by `connector` when
    /// `policy.handshake_timeout_ns` is `Some`.
    pub fn reconnect_from<T, F, C, W>(
        &mut self,
        lost_session: &ClientSession<T>,
        connector: F,
        now: C,
        wait: W,
    ) -> Result<ReconnectOutcome<T>, ReconnectError>
    where
        T: ClientTransport,
        F: FnMut() -> Result<T, TransportError>,
        C: FnMut() -> MonoTime,
        W: FnMut(u64),
    {
        self.sync_from_session(lost_session);
        self.reconnect(connector, now, wait)
    }

    /// Internal reconnect loop invoked after synchronizing state from the lost
    /// session via [`Self::reconnect_from`].
    ///
    /// Never spins on `now()`; each retry invokes `wait(delay_ns)` once for the
    /// deterministic delay computed by [`ReconnectPolicy::backoff_for_retry`].
    fn reconnect<T, F, C, W>(
        &mut self,
        mut connector: F,
        mut now: C,
        mut wait: W,
    ) -> Result<ReconnectOutcome<T>, ReconnectError>
    where
        T: ClientTransport,
        F: FnMut() -> Result<T, TransportError>,
        C: FnMut() -> MonoTime,
        W: FnMut(u64),
    {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-client::reconnect");

        if self.restarts >= self.policy.max_restarts {
            return Err(ReconnectError::RestartLimitExceeded {
                restarts: self.restarts,
                max_restarts: self.policy.max_restarts,
            });
        }
        if self.next_id > CLIENT_ID_MAX {
            return Err(ReconnectError::IdSpaceExhausted {
                next_id: self.next_id,
            });
        }
        if self.policy.max_attempts == 0 {
            return Err(ReconnectError::AttemptsExhausted {
                attempts: 0,
                max_attempts: 0,
                last_error: ReconnectAttemptError::NoAttemptsAllowed,
            });
        }

        let start = now();
        let old_epoch = self.current_epoch;
        let mut last_error = ReconnectAttemptError::NoAttemptsAllowed;

        for attempt in 1..=self.policy.max_attempts {
            let deadline = self
                .policy
                .handshake_timeout_ns
                .map(|ns| MonoTime::from_nanos(now().as_nanos().saturating_add(ns)));
            match connector() {
                Ok(transport) => match ClientSession::connect_with_next_id(
                    transport,
                    self.requested_session_version,
                    self.next_id,
                    Some(old_epoch),
                    deadline,
                ) {
                    Ok(session) => {
                        let new_epoch = session.welcome().epoch;
                        self.current_epoch = new_epoch;
                        if session.next_id() > self.next_id {
                            self.next_id = session.next_id();
                        }
                        self.restarts = self.restarts.saturating_add(1);
                        let elapsed_ns = now().as_nanos().saturating_sub(start.as_nanos());
                        return Ok(ReconnectOutcome {
                            session,
                            old_epoch,
                            new_epoch,
                            attempts: attempt,
                            restart_count: self.restarts,
                            elapsed_ns,
                        });
                    }
                    Err(err) => {
                        last_error = ReconnectAttemptError::Handshake(err);
                    }
                },
                Err(err) => {
                    last_error = ReconnectAttemptError::Transport(err);
                }
            }

            if attempt < self.policy.max_attempts {
                let delay_ns = self.policy.backoff_for_retry(attempt - 1);
                wait(delay_ns);
            }
        }

        Err(ReconnectError::AttemptsExhausted {
            attempts: self.policy.max_attempts,
            max_attempts: self.policy.max_attempts,
            last_error,
        })
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "unit tests for client reconnect loop and epoch handling"
)]
mod tests {
    use std::cell::Cell;
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    use kosmo_proto::{
        CLIENT_ID_MAX, CallError, DamageRectList, DispatchOutcome, Event, InterfaceId,
        MAX_FRAME_V2, ObjectId, RawDamageRect, ReplyStatus, ServerConfig, SessionNegotiator,
        SessionRole, ShellSurfaceRole, ViolationReason, encode_event, session_evt,
    };
    use kosmo_types::{
        BufferDesc, Epoch, FocusGen, HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet, MonoTime,
        PixelFormat,
    };

    use super::*;
    use crate::channel::{ChannelServerEnd, ChannelTransport};
    use crate::session::{ClientError, ClientEvent};

    fn encode_evt(object: ObjectId, event: &Event) -> Vec<u8> {
        let mut buf = [0_u8; MAX_FRAME_V2];
        let len = encode_event(object, event, &mut buf).unwrap();
        buf[..len].to_vec()
    }

    fn raw_frame(object: u32, opcode: u16, words: &[u32]) -> Vec<u8> {
        let len = 8 + words.len() * 4;
        let mut out = Vec::with_capacity(len);
        out.extend_from_slice(&object.to_le_bytes());
        out.extend_from_slice(&opcode.to_le_bytes());
        out.extend_from_slice(&(len as u16).to_le_bytes());
        for word in words {
            out.extend_from_slice(&word.to_le_bytes());
        }
        out
    }

    struct MockServerCounts {
        calls: Arc<AtomicUsize>,
        queued: Arc<AtomicUsize>,
        violations: Arc<Mutex<Vec<ViolationReason>>>,
    }

    fn make_mock_transport(
        cfg: ServerConfig,
        role: SessionRole,
        clock_ns: Arc<AtomicU64>,
    ) -> (ChannelTransport, ChannelServerEnd, MockServerCounts) {
        let clk = Arc::clone(&clock_ns);
        let (mut transport, server) =
            ChannelTransport::new_pair(move || MonoTime::from_nanos(clk.load(Ordering::Relaxed)));
        let neg = Arc::new(Mutex::new(SessionNegotiator::new(cfg, role)));
        let calls = Arc::new(AtomicUsize::new(0));
        let queued = Arc::new(AtomicUsize::new(0));
        let violations = Arc::new(Mutex::new(Vec::new()));
        let neg_hook = Arc::clone(&neg);
        let calls_hook = Arc::clone(&calls);
        let queued_hook = Arc::clone(&queued);
        let viol_hook = Arc::clone(&violations);
        transport.set_step_hook(move |srv| {
            let mut n = neg_hook.lock().unwrap();
            let mut buf = [0_u8; MAX_FRAME_V2];
            while let Some(len) = srv.take_queued(&mut buf) {
                queued_hook.fetch_add(1, Ordering::Relaxed);
                match n.handle_raw_request(&buf[..len], 0, 0) {
                    DispatchOutcome::Accepted => {}
                    DispatchOutcome::Violation(ev) => {
                        if let Event::Violation { reason, .. } = ev {
                            viol_hook.lock().unwrap().push(reason);
                        }
                        let _ = srv.post(&encode_evt(ObjectId::SESSION, &ev));
                        srv.close_server();
                        return;
                    }
                    _ => {}
                }
            }
            while let Some((len, mem)) = srv.take_call(&mut buf) {
                calls_hook.fetch_add(1, Ordering::Relaxed);
                let (att_objs, att_bytes) = match mem {
                    Some(m) => {
                        let b = m.len();
                        srv.drop_memory(m);
                        (1, b)
                    }
                    None => (0, 0),
                };
                match n.handle_raw_request(&buf[..len], att_objs, att_bytes) {
                    DispatchOutcome::Welcome(ev) => {
                        let _ = srv.reply(&encode_evt(ObjectId::SESSION, &ev));
                    }
                    DispatchOutcome::Reply {
                        event,
                        close_connection,
                    } => {
                        let _ = srv.reply(&encode_evt(ObjectId::SESSION, &event));
                        if close_connection {
                            srv.close_server();
                            return;
                        }
                    }
                    DispatchOutcome::Violation(ev) => {
                        if let Event::Violation { reason, .. } = ev {
                            viol_hook.lock().unwrap().push(reason);
                        }
                        let _ = srv.post(&encode_evt(ObjectId::SESSION, &ev));
                        srv.close_server();
                        return;
                    }
                    DispatchOutcome::Accepted => {}
                }
            }
        });
        (
            transport,
            server,
            MockServerCounts {
                calls,
                queued,
                violations,
            },
        )
    }

    #[test]
    fn host_default_policy_total_backoff_stays_within_400ms() {
        let policy = ReconnectPolicy::host_default();
        assert_eq!(policy.backoff_for_retry(0), 10_000_000);
        assert_eq!(policy.backoff_for_retry(1), 20_000_000);
        assert_eq!(policy.backoff_for_retry(2), 40_000_000);
        assert_eq!(policy.backoff_for_retry(3), 80_000_000);
        assert_eq!(policy.backoff_for_retry(4), 160_000_000);
        assert_eq!(policy.backoff_for_retry(5), 160_000_000);
        assert_eq!(policy.backoff_for_retry(63), 160_000_000);
        assert_eq!(policy.backoff_for_retry(u32::MAX), 160_000_000);
        assert_eq!(policy.max_total_backoff_ns(), 310_000_000);
        assert!(policy.max_total_backoff_ns() <= 400_000_000);
    }

    #[test]
    fn backoff_bounds_at_limit_and_over_limit_with_injected_clock() {
        let policy = ReconnectPolicy {
            initial_backoff_ns: 100,
            max_backoff_ns: 400,
            max_attempts: 4,
            max_restarts: 2,
            handshake_timeout_ns: Some(1_000),
        };
        // Retries: 0 -> 100, 1 -> 200, 2 -> 400 (exact at-limit), 3+ -> 400 (clamped, no overflow).
        assert_eq!(policy.backoff_for_retry(0), 100);
        assert_eq!(policy.backoff_for_retry(1), 200);
        assert_eq!(policy.backoff_for_retry(2), 400);
        assert_eq!(policy.backoff_for_retry(3), 400);
        assert_eq!(policy.backoff_for_retry(62), 400);
        assert_eq!(policy.backoff_for_retry(64), 400);
        assert_eq!(policy.backoff_for_retry(u32::MAX), 400);

        // Large initial_backoff_ns cannot wrap on shift multiplication.
        let huge = ReconnectPolicy {
            initial_backoff_ns: u64::MAX / 2,
            max_backoff_ns: u64::MAX - 1,
            max_attempts: 5,
            max_restarts: 1,
            handshake_timeout_ns: None,
        };
        assert_eq!(huge.backoff_for_retry(0), u64::MAX / 2);
        assert_eq!(huge.backoff_for_retry(1), u64::MAX - 1);
        assert_eq!(huge.backoff_for_retry(2), u64::MAX - 1);

        // At-limit: succeeds on exact attempt #max_attempts (4th attempt).
        let clock = Arc::new(AtomicU64::new(1_000));
        let mut rloop = ReconnectLoop::new(Epoch::new(1), 2, 5, policy);
        let calls = Cell::new(0_u32);
        let mut delays = Vec::new();
        let outcome = rloop
            .reconnect(
                || {
                    let n = calls.get() + 1;
                    calls.set(n);
                    if n < policy.max_attempts {
                        Err(TransportError::Closed)
                    } else {
                        let (t, _srv, _) = make_mock_transport(
                            ServerConfig::v0_v2(Epoch::new(2)),
                            SessionRole::APPLICATION,
                            Arc::clone(&clock),
                        );
                        Ok(t)
                    }
                },
                || MonoTime::from_nanos(clock.load(Ordering::Relaxed)),
                |delay| {
                    delays.push(delay);
                    clock.fetch_add(delay, Ordering::Relaxed);
                },
            )
            .expect("at-limit attempt #max_attempts must succeed");
        assert_eq!(calls.get(), 4);
        assert_eq!(outcome.attempts, 4);
        assert_eq!(outcome.old_epoch, Epoch::new(1));
        assert_eq!(outcome.new_epoch, Epoch::new(2));
        assert_eq!(delays, vec![100, 200, 400]);
        assert_eq!(outcome.elapsed_ns, 700);
        assert_eq!(outcome.session.next_id(), 5);

        // Over-limit: failing all max_attempts returns AttemptsExhausted.
        let mut fail_delays = Vec::new();
        let fail_calls = Cell::new(0_u32);
        let err = rloop
            .reconnect(
                || {
                    fail_calls.set(fail_calls.get() + 1);
                    Err::<ChannelTransport, _>(TransportError::Closed)
                },
                || MonoTime::from_nanos(clock.load(Ordering::Relaxed)),
                |delay| {
                    fail_delays.push(delay);
                    clock.fetch_add(delay, Ordering::Relaxed);
                },
            )
            .err()
            .expect("exhausting max_attempts must fail");
        assert_eq!(fail_calls.get(), 4);
        assert_eq!(fail_delays, vec![100, 200, 400]);
        assert_eq!(
            err,
            ReconnectError::AttemptsExhausted {
                attempts: 4,
                max_attempts: 4,
                last_error: ReconnectAttemptError::Transport(TransportError::Closed),
            }
        );

        // Zero max_attempts never invokes connector.
        let zero_policy = ReconnectPolicy {
            max_attempts: 0,
            ..policy
        };
        let mut zero_loop = ReconnectLoop::new(Epoch::new(1), 2, 2, zero_policy);
        let zero_calls = Cell::new(0_u32);
        let zero_err = zero_loop
            .reconnect(
                || {
                    zero_calls.set(zero_calls.get() + 1);
                    Err::<ChannelTransport, _>(TransportError::Closed)
                },
                || MonoTime::ZERO,
                |_| {},
            )
            .err()
            .unwrap();
        assert_eq!(zero_calls.get(), 0);
        assert_eq!(
            zero_err,
            ReconnectError::AttemptsExhausted {
                attempts: 0,
                max_attempts: 0,
                last_error: ReconnectAttemptError::NoAttemptsAllowed,
            }
        );
    }

    #[test]
    fn restart_bounds_at_limit_and_over_limit_never_calls_connector() {
        let policy = ReconnectPolicy {
            initial_backoff_ns: 10,
            max_backoff_ns: 40,
            max_attempts: 2,
            max_restarts: 2,
            handshake_timeout_ns: None,
        };
        let clock = Arc::new(AtomicU64::new(50));
        let mut rloop = ReconnectLoop::new(Epoch::new(1), 2, 2, policy);

        // Restart #1 -> epoch 2.
        let r1 = rloop
            .reconnect(
                || {
                    let (t, _, _) = make_mock_transport(
                        ServerConfig::v0_v2(Epoch::new(2)),
                        SessionRole::APPLICATION,
                        Arc::clone(&clock),
                    );
                    Ok(t)
                },
                || MonoTime::from_nanos(clock.load(Ordering::Relaxed)),
                |_| {},
            )
            .expect("restart #1 succeeds");
        assert_eq!(r1.restart_count, 1);
        assert_eq!(r1.new_epoch, Epoch::new(2));

        // Restart #2 (exact at-limit) -> epoch 3.
        let r2 = rloop
            .reconnect(
                || {
                    let (t, _, _) = make_mock_transport(
                        ServerConfig::v0_v2(Epoch::new(3)),
                        SessionRole::APPLICATION,
                        Arc::clone(&clock),
                    );
                    Ok(t)
                },
                || MonoTime::from_nanos(clock.load(Ordering::Relaxed)),
                |_| {},
            )
            .expect("restart #max_restarts succeeds");
        assert_eq!(r2.restart_count, 2);
        assert_eq!(r2.new_epoch, Epoch::new(3));

        // Restart #3 (over-limit) fails immediately without invoking connector closure.
        let connector_invoked = Cell::new(0_u32);
        let err = rloop
            .reconnect(
                || {
                    connector_invoked.set(connector_invoked.get() + 1);
                    let (t, _, _) = make_mock_transport(
                        ServerConfig::v0_v2(Epoch::new(4)),
                        SessionRole::APPLICATION,
                        Arc::clone(&clock),
                    );
                    Ok(t)
                },
                || MonoTime::from_nanos(clock.load(Ordering::Relaxed)),
                |_| {},
            )
            .err()
            .expect("restart #(max_restarts+1) must fail");
        assert_eq!(connector_invoked.get(), 0);
        assert_eq!(
            err,
            ReconnectError::RestartLimitExceeded {
                restarts: 2,
                max_restarts: 2,
            }
        );
    }

    #[test]
    fn session_lost_transitions_client_to_closed_and_hands_off_to_reconnect() {
        let clock = Arc::new(AtomicU64::new(100));
        let (t1, mut srv1, _) = make_mock_transport(
            ServerConfig::v0_v2(Epoch::new(1)),
            SessionRole::APPLICATION,
            Arc::clone(&clock),
        );
        let mut s1 = ClientSession::connect(t1, 2, None).unwrap();
        let mut rloop = ReconnectLoop::from_session(&s1, ReconnectPolicy::host_default());
        let surf1 = s1.create_surface(None).unwrap();
        assert_eq!(surf1, ObjectId::new(2).unwrap());

        // Emit reserved Session.Lost(epoch = 1) on v2.
        srv1.post(&encode_evt(
            ObjectId::SESSION,
            &Event::SessionLost {
                epoch: Epoch::new(1),
            },
        ))
        .unwrap();
        assert_eq!(s1.drain_events().unwrap(), 1);
        assert!(s1.is_closed());
        assert_eq!(s1.lost_epoch(), Some(Epoch::new(1)));
        assert_eq!(
            s1.pop_event(),
            Some(ClientEvent::SessionLost {
                epoch: Epoch::new(1)
            })
        );
        // Subsequent calls on lost session fail with Closed.
        assert_eq!(s1.create_surface(None), Err(ClientError::Closed));
        assert_eq!(s1.destroy_surface(surf1), Err(ClientError::Closed));

        // Hand off to ReconnectLoop -> fresh epoch 2 with non-regressing next_id = 3.
        let outcome = rloop
            .reconnect_from(
                &s1,
                || {
                    let (t2, _, _) = make_mock_transport(
                        ServerConfig::v0_v2(Epoch::new(2)),
                        SessionRole::APPLICATION,
                        Arc::clone(&clock),
                    );
                    Ok(t2)
                },
                || MonoTime::from_nanos(clock.load(Ordering::Relaxed)),
                |d| {
                    clock.fetch_add(d, Ordering::Relaxed);
                },
            )
            .expect("reconnect after Session.Lost succeeds");
        let mut s2 = outcome.session;
        assert_eq!(s2.welcome().epoch, Epoch::new(2));
        assert_eq!(s2.queued_sent(), 0);
        assert_eq!(s2.next_commit_seq(), 1);
        let surf2 = s2.create_surface(None).unwrap();
        assert_eq!(surf2.get(), surf1.get() + 1);
    }

    #[test]
    fn session_lost_zero_epoch_and_v1_reject_without_adopting_epoch() {
        let clock = Arc::new(AtomicU64::new(100));
        // v2 client receiving Session.Lost with mismatched epoch != Welcome.epoch drops it
        // cleanly without closing or adopting the mismatched epoch.
        let (t_mis, mut srv_mis, _) = make_mock_transport(
            ServerConfig::v0_v2(Epoch::new(5)),
            SessionRole::APPLICATION,
            Arc::clone(&clock),
        );
        let mut s_mis = ClientSession::connect(t_mis, 2, None).unwrap();
        for bad_epoch in [4_u64, 6_u64] {
            srv_mis
                .post(&encode_evt(
                    ObjectId::SESSION,
                    &Event::SessionLost {
                        epoch: Epoch::new(bad_epoch),
                    },
                ))
                .unwrap();
        }
        assert_eq!(s_mis.drain_events().unwrap(), 0);
        assert!(!s_mis.is_closed());
        assert_eq!(s_mis.lost_epoch(), None);
        assert!(s_mis.create_surface(None).is_ok());

        // v2 client receiving Session.Lost(epoch = 0) closes with OutOfRange.
        let (t_v2, mut srv_v2, _) = make_mock_transport(
            ServerConfig::v0_v2(Epoch::new(5)),
            SessionRole::APPLICATION,
            Arc::clone(&clock),
        );
        let mut s_v2 = ClientSession::connect(t_v2, 2, None).unwrap();
        let zero_lost = raw_frame(ObjectId::SESSION.get(), session_evt::LOST, &[0, 0]);
        srv_v2.post(&zero_lost).unwrap();
        assert_eq!(
            s_v2.drain_events(),
            Err(ClientError::Decode(ViolationReason::OutOfRange))
        );
        assert!(s_v2.is_closed());
        assert_eq!(s_v2.lost_epoch(), None);

        // v1 client receiving Session.Lost(epoch = 5) closes with UnknownOperation.
        let (t_v1, mut srv_v1, _) = make_mock_transport(
            ServerConfig::v0_default(Epoch::new(5)),
            SessionRole::APPLICATION,
            Arc::clone(&clock),
        );
        let mut s_v1 = ClientSession::connect(t_v1, 1, None).unwrap();
        let lost_frame = encode_evt(
            ObjectId::SESSION,
            &Event::SessionLost {
                epoch: Epoch::new(5),
            },
        );
        srv_v1.post(&lost_frame).unwrap();
        assert_eq!(
            s_v1.drain_events(),
            Err(ClientError::Decode(ViolationReason::UnknownOperation))
        );
        assert!(s_v1.is_closed());
        assert_eq!(s_v1.lost_epoch(), None);
    }

    #[test]
    fn reconnect_rejects_zero_equal_and_regressed_epochs_and_overflow_id() {
        let clock = Arc::new(AtomicU64::new(100));
        // Initial handshake with Welcome.epoch == 0 is refused even when prev_epoch is None.
        let (t_zero, _, _) = make_mock_transport(
            ServerConfig::v0_v2(Epoch::new(0)),
            SessionRole::APPLICATION,
            Arc::clone(&clock),
        );
        assert!(matches!(
            ClientSession::connect(t_zero, 2, None),
            Err(ClientError::InvalidState)
        ));
        let policy = ReconnectPolicy {
            initial_backoff_ns: 1,
            max_backoff_ns: 1,
            max_attempts: 1,
            max_restarts: 4,
            handshake_timeout_ns: None,
        };
        let mut rloop = ReconnectLoop::new(Epoch::new(5), 2, 10, policy);
        for bad_epoch in [0_u64, 5, 4] {
            let err = rloop
                .reconnect(
                    || {
                        let (t, _, _) = make_mock_transport(
                            ServerConfig::v0_v2(Epoch::new(bad_epoch)),
                            SessionRole::APPLICATION,
                            Arc::clone(&clock),
                        );
                        Ok(t)
                    },
                    || MonoTime::from_nanos(clock.load(Ordering::Relaxed)),
                    |_| {},
                )
                .err()
                .expect("stale/zero epoch must be rejected");
            assert_eq!(
                err,
                ReconnectError::AttemptsExhausted {
                    attempts: 1,
                    max_attempts: 1,
                    last_error: ReconnectAttemptError::Handshake(ClientError::InvalidState),
                }
            );
            assert_eq!(rloop.current_epoch(), Epoch::new(5));
            assert_eq!(rloop.restart_count(), 0);
        }

        // Exhausting CLIENT_ID_MAX across reconnect returns InvalidState on allocation,
        // and attempting a subsequent reconnect with min_next_id > CLIENT_ID_MAX fails
        // BEFORE sending Hello (0 calls) and without consuming a restart slot.
        let (t, _, _) = make_mock_transport(
            ServerConfig::v0_v2(Epoch::new(6)),
            SessionRole::APPLICATION,
            Arc::clone(&clock),
        );
        let mut s =
            ClientSession::connect_with_next_id(t, 2, CLIENT_ID_MAX, Some(Epoch::new(5)), None)
                .unwrap();
        let last = s.create_surface(None).unwrap();
        assert_eq!(last.get(), CLIENT_ID_MAX);
        assert_eq!(s.create_surface(None), Err(ClientError::InvalidState));
        assert!(s.next_id() > CLIENT_ID_MAX);

        let (t_over, _, counts_over) = make_mock_transport(
            ServerConfig::v0_v2(Epoch::new(7)),
            SessionRole::APPLICATION,
            Arc::clone(&clock),
        );
        assert!(matches!(
            ClientSession::connect_with_next_id(t_over, 2, s.next_id(), Some(Epoch::new(6)), None,),
            Err(ClientError::InvalidState)
        ));
        assert_eq!(
            counts_over.calls.load(Ordering::Relaxed),
            0,
            "exhausted min_next_id must fail before sending Session.Hello"
        );
        let multi_attempt_policy = ReconnectPolicy::host_default();
        let mut over_loop = ReconnectLoop::from_session(&s, multi_attempt_policy);
        let mut connector_calls = 0_u32;
        let mut wait_calls = 0_u32;
        let over_err = over_loop
            .reconnect_from(
                &s,
                || {
                    connector_calls += 1;
                    let (t_next, _, _) = make_mock_transport(
                        ServerConfig::v0_v2(Epoch::new(7)),
                        SessionRole::APPLICATION,
                        Arc::clone(&clock),
                    );
                    Ok(t_next)
                },
                || MonoTime::from_nanos(clock.load(Ordering::Relaxed)),
                |_| {
                    wait_calls += 1;
                },
            )
            .err()
            .expect("reconnect with exhausted next_id must fail");
        assert_eq!(
            over_err,
            ReconnectError::IdSpaceExhausted {
                next_id: s.next_id(),
            }
        );
        assert_eq!(
            connector_calls, 0,
            "exhausted next_id must not invoke connector even with multi-attempt policy"
        );
        assert_eq!(
            wait_calls, 0,
            "exhausted next_id must not invoke backoff wait"
        );
        assert_eq!(over_loop.restart_count(), 0);
    }

    #[test]
    fn old_epoch_buffer_released_never_unlocks_new_buffer_and_rejects_unknown_id() {
        let clock = Arc::new(AtomicU64::new(100));
        let (t1, mut srv1, _) = make_mock_transport(
            ServerConfig::v0_v2(Epoch::new(1)),
            SessionRole::APPLICATION,
            Arc::clone(&clock),
        );
        let mut s1 = ClientSession::connect(t1, 2, None).unwrap();
        let mut rloop = ReconnectLoop::from_session(&s1, ReconnectPolicy::host_default());
        let desc = BufferDesc::new(8, 8, 32, PixelFormat::Xrgb8888).unwrap();
        let buf1 = s1.create_buffer(desc, None).unwrap();
        let surf1 = s1.create_surface(None).unwrap();
        let _view1 = s1.create_app_view(surf1, None).unwrap();
        let mut dmg = DamageRectList::new();
        let _ = dmg.push(RawDamageRect::new(0, 0, 8, 8));
        let _seq1 = s1.commit_v2(surf1, buf1, dmg, 1).unwrap();
        assert!(s1.is_buffer_busy(buf1));

        // Server lost mid-in-flight commit; reconnect to epoch 2.
        srv1.post(&encode_evt(
            ObjectId::SESSION,
            &Event::SessionLost {
                epoch: Epoch::new(1),
            },
        ))
        .unwrap();
        assert_eq!(s1.drain_events().unwrap(), 1);
        assert!(s1.is_closed());

        let srv2_holder: Arc<Mutex<Option<ChannelServerEnd>>> = Arc::new(Mutex::new(None));
        let holder_ref = Arc::clone(&srv2_holder);
        let outcome = rloop
            .reconnect_from(
                &s1,
                || {
                    let (t2, srv2, _) = make_mock_transport(
                        ServerConfig::v0_v2(Epoch::new(2)),
                        SessionRole::APPLICATION,
                        Arc::clone(&clock),
                    );
                    *holder_ref.lock().unwrap() = Some(srv2);
                    Ok(t2)
                },
                || MonoTime::from_nanos(clock.load(Ordering::Relaxed)),
                |_| {},
            )
            .unwrap();
        let mut s2 = outcome.session;
        let mut srv2 = srv2_holder.lock().unwrap().take().unwrap();
        let buf2 = s2.create_buffer(desc, None).unwrap();
        let surf2 = s2.create_surface(None).unwrap();
        let _view2 = s2.create_app_view(surf2, None).unwrap();
        assert_ne!(buf2, buf1);
        assert!(buf2.get() > buf1.get());

        // Commit buf2 so it is in-flight Busy on epoch 2.
        let _seq2 = s2.commit_v2(surf2, buf2, dmg, 1).unwrap();
        assert!(s2.is_buffer_busy(buf2));

        // Inject raw wire Buffer.Released addressed to old epoch-1 buf1 onto epoch-2 session:
        // unknown object ID fails decode with UnknownObject, closes the violated session,
        // and NEVER unlocks epoch-2 buf2.
        srv2.post(&encode_evt(buf1, &Event::BufferReleased { commit_seq: 1 }))
            .unwrap();
        assert_eq!(
            s2.drain_events(),
            Err(ClientError::Decode(ViolationReason::UnknownObject))
        );
        assert!(s2.is_closed());
        assert!(
            s2.is_buffer_busy(buf2),
            "old epoch-1 Buffer.Released must never unlock epoch-2 buffer"
        );
    }

    #[test]
    fn old_epoch_handles_rejected_locally_with_zero_wire_frames_and_stale_events_dropped() {
        let clock = Arc::new(AtomicU64::new(100));
        let (t1, mut srv1, _) = make_mock_transport(
            ServerConfig::v0_v2(Epoch::new(1)),
            SessionRole::APPLICATION,
            Arc::clone(&clock),
        );
        let mut s1 = ClientSession::connect(t1, 2, None).unwrap();
        let seat1 = s1.bind_global(InterfaceId::Seat, 2, None).unwrap();
        let kb1 = s1.get_keyboard(seat1, None).unwrap();
        let desc = BufferDesc::new(8, 8, 32, PixelFormat::Xrgb8888).unwrap();
        let buf1 = s1.create_buffer(desc, None).unwrap();
        let surf1 = s1.create_surface(None).unwrap();
        let view1 = s1.create_app_view(surf1, None).unwrap();
        let fc1 = s1.request_frame(surf1, None).unwrap();
        let mut dmg = DamageRectList::new();
        let _ = dmg.push(RawDamageRect::new(0, 0, 8, 8));
        let seq1 = s1.commit_v2(surf1, buf1, dmg, 1).unwrap();
        let fb1 = s1.request_feedback(surf1, seq1, None).unwrap();
        let last_id_epoch1 = fb1.get();

        // Transition s1 to closed via Session.Lost.
        srv1.post(&encode_evt(
            ObjectId::SESSION,
            &Event::SessionLost {
                epoch: Epoch::new(1),
            },
        ))
        .unwrap();
        assert_eq!(s1.drain_events().unwrap(), 1);
        assert!(s1.is_closed());
        // All 7 old-epoch handle operations fail Closed on the old session.
        assert_eq!(s1.get_keyboard(seat1, None), Err(ClientError::Closed));
        assert_eq!(s1.destroy_keyboard(kb1), Err(ClientError::Closed));
        assert_eq!(s1.destroy_buffer(buf1), Err(ClientError::Closed));
        assert_eq!(s1.destroy_surface(surf1), Err(ClientError::Closed));
        assert_eq!(s1.destroy_app_view(view1), Err(ClientError::Closed));
        assert_eq!(s1.destroy_frame_credit(fc1), Err(ClientError::Closed));
        assert_eq!(s1.destroy_feedback(fb1), Err(ClientError::Closed));

        // Reconnect onto epoch 2.
        let mut rloop = ReconnectLoop::from_session(&s1, ReconnectPolicy::host_default());
        let srv2_holder: Arc<Mutex<Option<(ChannelServerEnd, MockServerCounts)>>> =
            Arc::new(Mutex::new(None));
        let holder_ref = Arc::clone(&srv2_holder);
        let outcome = rloop
            .reconnect_from(
                &s1,
                || {
                    let (t2, srv2, counts2) = make_mock_transport(
                        ServerConfig::v0_v2(Epoch::new(2)),
                        SessionRole::APPLICATION,
                        Arc::clone(&clock),
                    );
                    *holder_ref.lock().unwrap() = Some((srv2, counts2));
                    Ok(t2)
                },
                || MonoTime::from_nanos(clock.load(Ordering::Relaxed)),
                |_| {},
            )
            .unwrap();
        let mut s2 = outcome.session;
        let (mut srv2, counts2) = srv2_holder.lock().unwrap().take().unwrap();
        let calls_after_hello = counts2.calls.load(Ordering::Relaxed);
        let queued_after_hello = counts2.queued.load(Ordering::Relaxed);
        assert_eq!(calls_after_hello, 1); // Hello only
        assert_eq!(queued_after_hello, 0);

        // Using any of the 7 epoch-1 handles on epoch-2 session fails locally with InvalidState
        // and emits ZERO wire frames to the server!
        assert_eq!(s2.get_keyboard(seat1, None), Err(ClientError::InvalidState));
        assert_eq!(s2.destroy_seat(seat1), Err(ClientError::InvalidState));
        assert_eq!(s2.destroy_keyboard(kb1), Err(ClientError::InvalidState));
        assert_eq!(s2.destroy_buffer(buf1), Err(ClientError::InvalidState));
        assert_eq!(s2.destroy_surface(surf1), Err(ClientError::InvalidState));
        assert_eq!(
            s2.create_app_view(surf1, None),
            Err(ClientError::InvalidState)
        );
        assert_eq!(s2.destroy_app_view(view1), Err(ClientError::InvalidState));
        assert_eq!(
            s2.request_frame(surf1, None),
            Err(ClientError::InvalidState)
        );
        assert_eq!(s2.destroy_frame_credit(fc1), Err(ClientError::InvalidState));
        assert_eq!(
            s2.request_feedback(surf1, 1, None),
            Err(ClientError::InvalidState)
        );
        assert_eq!(s2.destroy_feedback(fb1), Err(ClientError::InvalidState));
        assert_eq!(
            s2.commit_v2(surf1, buf1, dmg, 2),
            Err(ClientError::InvalidState)
        );
        assert_eq!(counts2.calls.load(Ordering::Relaxed), calls_after_hello);
        assert_eq!(counts2.queued.load(Ordering::Relaxed), queued_after_hello);
        assert!(counts2.violations.lock().unwrap().is_empty());

        // Newly allocated epoch-2 objects start strictly above last_id_epoch1 and succeed.
        let seat2 = s2.bind_global(InterfaceId::Seat, 2, None).unwrap();
        assert_eq!(seat2.get(), last_id_epoch1 + 1);
        let kb2 = s2.get_keyboard(seat2, None).unwrap();
        let buf2 = s2.create_buffer(desc, None).unwrap();
        let surf2 = s2.create_surface(None).unwrap();
        let _view2 = s2.create_app_view(surf2, None).unwrap();
        let _fc2 = s2.request_frame(surf2, None).unwrap();
        let seq2 = s2.commit_v2(surf2, buf2, dmg, 9).unwrap();
        assert_eq!(seq2, 1);
        let _fb2 = s2.request_feedback(surf2, seq2, None).unwrap();

        // Inject stale epoch-1 Enter/KeyV2/Leave on v2 kb2 -> 0 delivered!
        let sample_key = KeyEvent {
            usage: HidUsage::new(0x07, 0x04),
            action: KeyAction::Press,
            meaning: KeyMeaning::Char('a'),
            mods: ModSet::EMPTY,
            time: MonoTime::from_nanos(10),
            synthetic: false,
        };
        for ev in [
            Event::KeyboardEnter {
                surface: surf2,
                epoch: Epoch::new(1),
                focus_gen: FocusGen::new(1),
            },
            Event::KeyboardKeyV2 {
                surface: surf2,
                epoch: Epoch::new(1),
                focus_gen: FocusGen::new(1),
                event: sample_key,
                trace: 77,
            },
            Event::KeyboardLeave {
                surface: surf2,
                epoch: Epoch::new(1),
                focus_gen: FocusGen::new(1),
            },
        ] {
            srv2.post(&encode_evt(kb2, &ev)).unwrap();
        }
        assert_eq!(s2.drain_events().unwrap(), 0);
        assert_eq!(s2.pop_event(), None);

        // Also test v1 KeyboardKey stale-epoch filtering on a v1 keyboard reconnect.
        let (tv1, mut srv_v1, _) = make_mock_transport(
            ServerConfig::v0_default(Epoch::new(2)),
            SessionRole::APPLICATION,
            Arc::clone(&clock),
        );
        let mut sv1 = ClientSession::connect_with_next_id(
            tv1,
            1,
            last_id_epoch1 + 1,
            Some(Epoch::new(1)),
            None,
        )
        .unwrap();
        let seat_v1 = sv1.bind_global(InterfaceId::Seat, 1, None).unwrap();
        let kb_v1 = sv1.get_keyboard(seat_v1, None).unwrap();
        let surf_v1 = sv1.create_surface(None).unwrap();
        srv_v1
            .post(&encode_evt(
                kb_v1,
                &Event::KeyboardKey {
                    surface: surf_v1,
                    epoch: Epoch::new(1),
                    focus_gen: FocusGen::new(1),
                    event: sample_key,
                },
            ))
            .unwrap();
        assert_eq!(sv1.drain_events().unwrap(), 0);
        srv_v1
            .post(&encode_evt(
                kb_v1,
                &Event::KeyboardKey {
                    surface: surf_v1,
                    epoch: Epoch::new(2),
                    focus_gen: FocusGen::new(1),
                    event: sample_key,
                },
            ))
            .unwrap();
        assert_eq!(sv1.drain_events().unwrap(), 1);
        assert!(matches!(
            sv1.pop_event(),
            Some(ClientEvent::KeyboardKey { epoch, .. }) if epoch == Epoch::new(2)
        ));

        // New epoch-2 Enter/KeyV2/Leave deliver in order.
        for ev in [
            Event::KeyboardEnter {
                surface: surf2,
                epoch: Epoch::new(2),
                focus_gen: FocusGen::new(1),
            },
            Event::KeyboardKeyV2 {
                surface: surf2,
                epoch: Epoch::new(2),
                focus_gen: FocusGen::new(1),
                event: sample_key,
                trace: 88,
            },
            Event::KeyboardLeave {
                surface: surf2,
                epoch: Epoch::new(2),
                focus_gen: FocusGen::new(1),
            },
        ] {
            srv2.post(&encode_evt(kb2, &ev)).unwrap();
        }
        assert_eq!(s2.drain_events().unwrap(), 3);
        assert!(matches!(
            s2.pop_event(),
            Some(ClientEvent::KeyboardEnter { epoch, .. }) if epoch == Epoch::new(2)
        ));
        assert!(matches!(
            s2.pop_event(),
            Some(ClientEvent::KeyboardKeyV2 { epoch, trace: 88, .. }) if epoch == Epoch::new(2)
        ));
        assert!(matches!(
            s2.pop_event(),
            Some(ClientEvent::KeyboardLeave { epoch, .. }) if epoch == Epoch::new(2)
        ));
    }

    #[test]
    fn shell_reconnect_reauthenticates_and_invalidates_old_handles_while_app_denied() {
        let clock = Arc::new(AtomicU64::new(100));
        let (t1, mut srv1, _) = make_mock_transport(
            ServerConfig::v0_v2(Epoch::new(1)),
            SessionRole::SHELL,
            Arc::clone(&clock),
        );
        let mut s1 = ClientSession::connect(t1, 2, None).unwrap();
        let mut rloop = ReconnectLoop::from_session(&s1, ReconnectPolicy::host_default());
        assert_eq!(s1.welcome().has_shell_manager(), Some(2));
        let mgr1 = s1.bind_shell_manager(2, None).unwrap();
        let surf1 = s1.create_surface(None).unwrap();
        let ss1 = s1
            .create_shell_surface(mgr1, surf1, ShellSurfaceRole::StatusBar, None)
            .unwrap();
        let last_shell_id = ss1.get();

        srv1.post(&encode_evt(
            ObjectId::SESSION,
            &Event::SessionLost {
                epoch: Epoch::new(1),
            },
        ))
        .unwrap();
        assert_eq!(s1.drain_events().unwrap(), 1);
        assert!(s1.is_closed());

        let counts2_holder: Arc<Mutex<Option<MockServerCounts>>> = Arc::new(Mutex::new(None));
        let holder_ref = Arc::clone(&counts2_holder);
        let outcome = rloop
            .reconnect_from(
                &s1,
                || {
                    let (t2, _srv2, counts2) = make_mock_transport(
                        ServerConfig::v0_v2(Epoch::new(2)),
                        SessionRole::SHELL,
                        Arc::clone(&clock),
                    );
                    *holder_ref.lock().unwrap() = Some(counts2);
                    Ok(t2)
                },
                || MonoTime::from_nanos(clock.load(Ordering::Relaxed)),
                |_| {},
            )
            .unwrap();
        let mut s2 = outcome.session;
        let counts2 = counts2_holder.lock().unwrap().take().unwrap();
        assert_eq!(s2.welcome().has_shell_manager(), Some(2));
        let calls_after_hello = counts2.calls.load(Ordering::Relaxed);
        let queued_after_hello = counts2.queued.load(Ordering::Relaxed);

        // Old epoch-1 shell handles fail locally with InvalidState and 0 wire frames.
        assert_eq!(
            s2.activate_view(mgr1, 1, None),
            Err(ClientError::InvalidState)
        );
        assert_eq!(
            s2.destroy_shell_manager(mgr1),
            Err(ClientError::InvalidState)
        );
        assert_eq!(
            s2.destroy_shell_surface(ss1),
            Err(ClientError::InvalidState)
        );
        assert_eq!(counts2.calls.load(Ordering::Relaxed), calls_after_hello);
        assert_eq!(counts2.queued.load(Ordering::Relaxed), queued_after_hello);

        // Fresh shell objects allocate strictly above last_shell_id and succeed.
        let mgr2 = s2.bind_shell_manager(2, None).unwrap();
        assert_eq!(mgr2.get(), last_shell_id + 1);
        let surf2 = s2.create_surface(None).unwrap();
        let ss2 = s2
            .create_shell_surface(mgr2, surf2, ShellSurfaceRole::StatusBar, None)
            .unwrap();
        assert!(ss2.get() > mgr2.get());

        // Application session reconnecting on epoch 2 omits ShellManager and denies Bind(0x0100).
        let (ta1, _, _) = make_mock_transport(
            ServerConfig::v0_v2(Epoch::new(1)),
            SessionRole::APPLICATION,
            Arc::clone(&clock),
        );
        let sa1 = ClientSession::connect(ta1, 2, None).unwrap();
        let mut app_loop = ReconnectLoop::from_session(&sa1, ReconnectPolicy::host_default());
        let app_outcome = app_loop
            .reconnect_from(
                &sa1,
                || {
                    let (ta2, _, _) = make_mock_transport(
                        ServerConfig::v0_v2(Epoch::new(2)),
                        SessionRole::APPLICATION,
                        Arc::clone(&clock),
                    );
                    Ok(ta2)
                },
                || MonoTime::from_nanos(clock.load(Ordering::Relaxed)),
                |_| {},
            )
            .unwrap();
        let mut sa2 = app_outcome.session;
        assert_eq!(sa2.welcome().has_shell_manager(), None);
        assert_eq!(
            sa2.bind_shell_manager(2, None),
            Err(ClientError::UnsupportedInterface)
        );
        // Raw wire Bind(0x0100) on application session gets PermissionDenied(3) while staying open.
        let bind_req = kosmo_proto::Request::Bind {
            queued_before: 0,
            interface: InterfaceId::ShellManager.number(),
            version: 2,
            new_id: ObjectId::new(sa2.next_id()).unwrap(),
        };
        let mut req_buf = [0_u8; MAX_FRAME_V2];
        let req_len =
            kosmo_proto::encode_request(ObjectId::SESSION, &bind_req, &mut req_buf).unwrap();
        let mut rep_buf = [0_u8; MAX_FRAME_V2];
        let rep_len = sa2
            .transport_mut()
            .call(&req_buf[..req_len], None, &mut rep_buf, None)
            .unwrap();
        let table = kosmo_proto::ObjectTable::with_session(2).unwrap();
        let decoded = kosmo_proto::decode_event(&rep_buf[..rep_len], &table).unwrap();
        assert_eq!(
            decoded.event,
            Event::Reply {
                status: ReplyStatus::Error(CallError::PermissionDenied),
                detail: u32::from(InterfaceId::ShellManager.number()),
            }
        );
        // Session remains established after Class A denial.
        let _surf_ok = sa2.create_surface(None).unwrap();
    }
}
