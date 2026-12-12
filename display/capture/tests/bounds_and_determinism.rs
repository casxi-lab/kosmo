use kosmo_capture::{
    BuildProfile, CaptureAuth, CaptureId, CaptureScope, CaptureTarget, DenyReason, Input, Limits,
    Outcome, Output, Rejection, SessionKey, SurfaceKey,
};
use kosmo_types::MonoTime;

fn ts(n: u64) -> MonoTime {
    MonoTime::from_nanos(n)
}

#[test]
fn capacity_bounds_and_monotonic_capture_id_exhaustion_are_enforced() {
    let mut auth = CaptureAuth::new(
        BuildProfile::Test,
        Limits {
            grants: 2,
            active_captures: 2,
            uncapturable_surfaces: 1,
        },
    )
    .unwrap();
    let s0 = SessionKey::new(1);
    let s1 = SessionKey::new(2);
    let s2 = SessionKey::new(3);

    // Fill grants to exact limit (2), reject 3rd.
    assert_eq!(
        auth.step(Input::GrantRole {
            session: s0,
            scope: CaptureScope::AllOutputs,
            expires_at: ts(50),
            now: ts(10),
        }),
        Outcome::Accepted(vec![])
    );
    assert_eq!(
        auth.step(Input::GrantRole {
            session: s1,
            scope: CaptureScope::AllOutputs,
            expires_at: ts(50),
            now: ts(10),
        }),
        Outcome::Accepted(vec![])
    );
    let before_grant_full = auth.clone();
    assert_eq!(
        auth.step(Input::GrantRole {
            session: s2,
            scope: CaptureScope::AllOutputs,
            expires_at: ts(50),
            now: ts(10),
        }),
        Outcome::Accepted(vec![Output::CaptureDenied {
            session: s2,
            reason: DenyReason::GrantsFull,
        }])
    );
    assert_eq!(auth, before_grant_full);

    // Fill active captures to exact limit (2), reject 3rd.
    let _ = auth.step(Input::StartCapture {
        session: s0,
        target: CaptureTarget::AllOutputs,
        now: ts(10),
    });
    let _ = auth.step(Input::StartCapture {
        session: s1,
        target: CaptureTarget::AllOutputs,
        now: ts(10),
    });
    let before_active_full = auth.clone();
    assert_eq!(
        auth.step(Input::StartCapture {
            session: s0,
            target: CaptureTarget::AllOutputs,
            now: ts(10),
        }),
        Outcome::Accepted(vec![Output::CaptureDenied {
            session: s0,
            reason: DenyReason::ActiveCapturesFull,
        }])
    );
    assert_eq!(auth, before_active_full);

    // Stopping id 1 and restarting allocates strictly larger id 3 (never reuses 1).
    let _ = auth.step(Input::StopCapture {
        capture_id: CaptureId::new(1),
    });
    assert_eq!(
        auth.step(Input::StartCapture {
            session: s0,
            target: CaptureTarget::AllOutputs,
            now: ts(10),
        }),
        Outcome::Accepted(vec![Output::CaptureAllowed {
            capture_id: CaptureId::new(3),
            mask_surfaces: vec![],
        }])
    );
    assert_eq!(auth.next_capture_id(), CaptureId::new(4));

    // Exhausting CaptureId at u64::MAX denies with CaptureIdExhausted leaving state unchanged.
    let mut near_max = CaptureAuth::with_initial_capture_id(
        BuildProfile::Test,
        Limits::DEFAULT,
        CaptureId::new(u64::MAX - 1),
    )
    .unwrap();
    let _ = near_max.step(Input::GrantRole {
        session: s0,
        scope: CaptureScope::AllOutputs,
        expires_at: ts(50),
        now: ts(10),
    });
    assert_eq!(
        near_max.step(Input::StartCapture {
            session: s0,
            target: CaptureTarget::AllOutputs,
            now: ts(10),
        }),
        Outcome::Accepted(vec![
            Output::CaptureAllowed {
                capture_id: CaptureId::new(u64::MAX - 1),
                mask_surfaces: vec![],
            },
            Output::IndicatorCaptureActive(true),
        ])
    );
    assert_eq!(near_max.next_capture_id(), CaptureId::MAX);
    let before_exhaust = near_max.clone();
    assert_eq!(
        near_max.step(Input::StartCapture {
            session: s0,
            target: CaptureTarget::AllOutputs,
            now: ts(10),
        }),
        Outcome::Accepted(vec![Output::CaptureDenied {
            session: s0,
            reason: DenyReason::CaptureIdExhausted,
        }])
    );
    assert_eq!(near_max, before_exhaust);
}

#[test]
fn deterministic_replay_and_extreme_timestamps_never_panic() {
    let script = [
        Input::Tick { now: ts(0) },
        Input::SetUncapturable {
            surface: SurfaceKey::new(5),
            uncapturable: true,
        },
        Input::GrantRole {
            session: SessionKey::new(1),
            scope: CaptureScope::AllOutputs,
            expires_at: ts(u64::MAX),
            now: ts(u64::MAX - 1),
        },
        Input::StartCapture {
            session: SessionKey::new(1),
            target: CaptureTarget::AllOutputs,
            now: ts(u64::MAX - 1),
        },
        Input::Tick {
            now: ts(u64::MAX - 2),
        },
        Input::Tick { now: ts(u64::MAX) },
        Input::SessionClosed {
            session: SessionKey::new(1),
        },
        Input::RevokeRole {
            session: SessionKey::new(99),
        },
    ];

    let run = || {
        let mut auth = CaptureAuth::new(BuildProfile::Test, Limits::DEFAULT).unwrap();
        let outcomes: Vec<Outcome> = script.iter().map(|&inp| auth.step(inp)).collect();
        (auth, outcomes)
    };

    let (auth_a, outcomes_a) = run();
    let (auth_b, outcomes_b) = run();
    assert_eq!(auth_a, auth_b);
    assert_eq!(outcomes_a, outcomes_b);
    // Idle Tick, idle SessionClosed, and idle RevokeRole emit zero spurious outputs.
    assert_eq!(outcomes_a[0], Outcome::Accepted(vec![]));
    assert_eq!(outcomes_a[4], Outcome::Rejected(Rejection::TimeRegressed));
    assert_eq!(outcomes_a[6], Outcome::Accepted(vec![]));
    assert_eq!(outcomes_a[7], Outcome::Accepted(vec![]));
    assert!(!auth_a.capture_active());
    assert_eq!(auth_a.last_time(), ts(u64::MAX));
}
