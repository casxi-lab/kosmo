use kosmo_capture::{
    BuildProfile, CaptureAuth, CaptureId, CaptureScope, CaptureTarget, DenyReason, Grant, Input,
    Limits, Outcome, Output, OutputKey, Rejection, SessionKey, StopReason, SurfaceKey,
};
use kosmo_types::MonoTime;

fn ts(n: u64) -> MonoTime {
    MonoTime::from_nanos(n)
}

#[test]
fn grant_role_validates_expiry_capacity_time_and_allows_in_place_update() {
    let mut auth = CaptureAuth::new(
        BuildProfile::Test,
        Limits {
            grants: 1,
            active_captures: 2,
            uncapturable_surfaces: 2,
        },
    )
    .unwrap();
    let s0 = SessionKey::new(1);
    let s1 = SessionKey::new(2);

    // Valid initial grant at t = 10, expires at 50.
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
        auth.grant(s0),
        Some(Grant {
            scope: CaptureScope::AllOutputs,
            expires_at: ts(50),
        })
    );
    let snapshot = auth.clone();

    // Invalid expiry: expires_at == now and expires_at < now.
    assert_eq!(
        auth.step(Input::GrantRole {
            session: s0,
            scope: CaptureScope::AllOutputs,
            expires_at: ts(10),
            now: ts(10),
        }),
        Outcome::Accepted(vec![Output::CaptureDenied {
            session: s0,
            reason: DenyReason::InvalidExpiry,
        }])
    );
    assert_eq!(auth, snapshot);

    assert_eq!(
        auth.step(Input::GrantRole {
            session: s0,
            scope: CaptureScope::AllOutputs,
            expires_at: ts(5),
            now: ts(10),
        }),
        Outcome::Accepted(vec![Output::CaptureDenied {
            session: s0,
            reason: DenyReason::InvalidExpiry,
        }])
    );
    assert_eq!(auth, snapshot);

    // Regressed time denied without mutating state.
    assert_eq!(
        auth.step(Input::GrantRole {
            session: s0,
            scope: CaptureScope::AllOutputs,
            expires_at: ts(100),
            now: ts(9),
        }),
        Outcome::Accepted(vec![Output::CaptureDenied {
            session: s0,
            reason: DenyReason::TimeRegressed,
        }])
    );
    assert_eq!(auth, snapshot);

    // New session beyond grants limit is denied without mutating state.
    assert_eq!(
        auth.step(Input::GrantRole {
            session: s1,
            scope: CaptureScope::AllOutputs,
            expires_at: ts(60),
            now: ts(15),
        }),
        Outcome::Accepted(vec![Output::CaptureDenied {
            session: s1,
            reason: DenyReason::GrantsFull,
        }])
    );
    assert_eq!(auth, snapshot);

    // Replacing an existing session's grant succeeds even at full capacity.
    let u0 = SurfaceKey::new(7);
    assert_eq!(
        auth.step(Input::GrantRole {
            session: s0,
            scope: CaptureScope::Surface(u0),
            expires_at: ts(80),
            now: ts(15),
        }),
        Outcome::Accepted(vec![])
    );
    assert_eq!(
        auth.grant(s0),
        Some(Grant {
            scope: CaptureScope::Surface(u0),
            expires_at: ts(80),
        })
    );

    // At s0's expiry (t = 80), s1 can claim the single grant slot because s0's grant is expired.
    assert_eq!(
        auth.step(Input::GrantRole {
            session: s1,
            scope: CaptureScope::AllOutputs,
            expires_at: ts(120),
            now: ts(80),
        }),
        Outcome::Accepted(vec![])
    );
    assert_eq!(auth.grant(s0), None);
    assert_eq!(
        auth.grant(s1),
        Some(Grant {
            scope: CaptureScope::AllOutputs,
            expires_at: ts(120),
        })
    );
}

#[test]
fn narrowing_or_shortening_existing_grant_enforces_on_active_captures() {
    let mut auth = CaptureAuth::new(BuildProfile::Test, Limits::DEFAULT).unwrap();
    let s0 = SessionKey::new(1);
    let s1 = SessionKey::new(2);
    let o0 = OutputKey::new(1);
    let o1 = OutputKey::new(2);
    let u0 = SurfaceKey::new(10);
    let u1 = SurfaceKey::new(11);

    let _ = auth.step(Input::GrantRole {
        session: s0,
        scope: CaptureScope::AllOutputs,
        expires_at: ts(100),
        now: ts(10),
    });
    let _ = auth.step(Input::GrantRole {
        session: s1,
        scope: CaptureScope::AllOutputs,
        expires_at: ts(100),
        now: ts(10),
    });
    let _ = auth.step(Input::StartCapture {
        session: s0,
        target: CaptureTarget::Output(o0),
        now: ts(10),
    }); // id 1
    let _ = auth.step(Input::StartCapture {
        session: s0,
        target: CaptureTarget::Surface(u0),
        now: ts(10),
    }); // id 2
    let _ = auth.step(Input::StartCapture {
        session: s1,
        target: CaptureTarget::Output(o1),
        now: ts(10),
    }); // id 3 (peer session)

    // Narrow s0's scope to Surface(u0) and shorten expiry to 30: s0's Output(o0) stops
    // immediately, s0's Surface(u0) is clamped to 30, and peer s1's Output(o1) is neither
    // revoked nor shortened.
    assert_eq!(
        auth.step(Input::GrantRole {
            session: s0,
            scope: CaptureScope::Surface(u0),
            expires_at: ts(30),
            now: ts(20),
        }),
        Outcome::Accepted(vec![Output::CaptureStopped {
            capture_id: CaptureId::new(1),
            reason: StopReason::RoleRevoked,
        }])
    );
    assert!(auth.capture_active());
    assert_eq!(auth.active_capture(CaptureId::new(1)), None);
    assert_eq!(
        auth.active_capture(CaptureId::new(2)).unwrap().expires_at,
        ts(30)
    );
    assert_eq!(
        auth.active_capture(CaptureId::new(3)).unwrap().expires_at,
        ts(100)
    );

    // Extending s0's grant does not extend its already-running capture beyond its clamped expiry.
    assert_eq!(
        auth.step(Input::GrantRole {
            session: s0,
            scope: CaptureScope::Surface(u0),
            expires_at: ts(200),
            now: ts(25),
        }),
        Outcome::Accepted(vec![])
    );
    assert_eq!(
        auth.active_capture(CaptureId::new(2)).unwrap().expires_at,
        ts(30)
    );

    // Tick at 30 expires s0's clamped capture while s1 keeps capture active; stopping s1 turns it off.
    assert_eq!(
        auth.step(Input::Tick { now: ts(30) }),
        Outcome::Accepted(vec![Output::CaptureStopped {
            capture_id: CaptureId::new(2),
            reason: StopReason::Expired,
        }])
    );
    assert!(auth.capture_active());
    assert_eq!(
        auth.step(Input::StopCapture {
            capture_id: CaptureId::new(3),
        }),
        Outcome::Accepted(vec![
            Output::CaptureStopped {
                capture_id: CaptureId::new(3),
                reason: StopReason::ExplicitStop,
            },
            Output::IndicatorCaptureActive(false),
        ])
    );
    assert!(!auth.capture_active());

    // Narrowing a grant when it stops the sole remaining active capture also turns indicator off.
    let _ = auth.step(Input::GrantRole {
        session: s0,
        scope: CaptureScope::Surface(u0),
        expires_at: ts(100),
        now: ts(35),
    });
    let _ = auth.step(Input::StartCapture {
        session: s0,
        target: CaptureTarget::Surface(u0),
        now: ts(35),
    }); // id 4
    assert!(auth.capture_active());
    assert_eq!(
        auth.step(Input::GrantRole {
            session: s0,
            scope: CaptureScope::Surface(u1),
            expires_at: ts(100),
            now: ts(40),
        }),
        Outcome::Accepted(vec![
            Output::CaptureStopped {
                capture_id: CaptureId::new(4),
                reason: StopReason::RoleRevoked,
            },
            Output::IndicatorCaptureActive(false),
        ])
    );
    assert!(!auth.capture_active());

    // GrantRole for peer s1 at now == s0's expiry stops s0's sole active capture and turns
    // the indicator off atomically.
    let _ = auth.step(Input::StartCapture {
        session: s0,
        target: CaptureTarget::Surface(u1),
        now: ts(50),
    }); // id 5 (expires at 100)
    assert!(auth.capture_active());
    assert_eq!(
        auth.step(Input::GrantRole {
            session: s1,
            scope: CaptureScope::AllOutputs,
            expires_at: ts(150),
            now: ts(100),
        }),
        Outcome::Accepted(vec![
            Output::CaptureStopped {
                capture_id: CaptureId::new(5),
                reason: StopReason::Expired,
            },
            Output::IndicatorCaptureActive(false),
        ])
    );
    assert!(!auth.capture_active());
    assert_eq!(auth.grant(s0), None);
}

#[test]
fn capture_without_role_is_denied_without_mutating_state() {
    let mut auth = CaptureAuth::new(BuildProfile::Test, Limits::DEFAULT).unwrap();
    let s0 = SessionKey::new(1);
    let snapshot = auth.clone();

    assert_eq!(
        auth.step(Input::StartCapture {
            session: s0,
            target: CaptureTarget::AllOutputs,
            now: ts(5),
        }),
        Outcome::Accepted(vec![Output::CaptureDenied {
            session: s0,
            reason: DenyReason::NoRole,
        }])
    );
    assert_eq!(auth, snapshot);
    assert!(!auth.capture_active());

    // After grant + idle revoke, no spurious indicator output is emitted and capture is denied.
    let _ = auth.step(Input::GrantRole {
        session: s0,
        scope: CaptureScope::AllOutputs,
        expires_at: ts(50),
        now: ts(5),
    });
    assert_eq!(
        auth.step(Input::RevokeRole { session: s0 }),
        Outcome::Accepted(vec![])
    );
    let after_revoke = auth.clone();
    assert_eq!(
        auth.step(Input::StartCapture {
            session: s0,
            target: CaptureTarget::AllOutputs,
            now: ts(6),
        }),
        Outcome::Accepted(vec![Output::CaptureDenied {
            session: s0,
            reason: DenyReason::NoRole,
        }])
    );
    assert_eq!(auth, after_revoke);

    // After grant + idle SessionClosed, no spurious indicator output is emitted and capture is denied.
    let _ = auth.step(Input::GrantRole {
        session: s0,
        scope: CaptureScope::AllOutputs,
        expires_at: ts(50),
        now: ts(7),
    });
    assert_eq!(
        auth.step(Input::SessionClosed { session: s0 }),
        Outcome::Accepted(vec![])
    );
    let after_close = auth.clone();
    assert_eq!(
        auth.step(Input::StartCapture {
            session: s0,
            target: CaptureTarget::AllOutputs,
            now: ts(8),
        }),
        Outcome::Accepted(vec![Output::CaptureDenied {
            session: s0,
            reason: DenyReason::NoRole,
        }])
    );
    assert_eq!(auth, after_close);
}

#[test]
fn expired_grant_denies_capture_and_tick_terminates_expired_captures_in_order() {
    let mut auth = CaptureAuth::new(BuildProfile::Test, Limits::DEFAULT).unwrap();
    let s0 = SessionKey::new(1);
    let s1 = SessionKey::new(2);

    let _ = auth.step(Input::GrantRole {
        session: s0,
        scope: CaptureScope::AllOutputs,
        expires_at: ts(20),
        now: ts(10),
    });
    let _ = auth.step(Input::GrantRole {
        session: s1,
        scope: CaptureScope::AllOutputs,
        expires_at: ts(30),
        now: ts(10),
    });

    // Regressed time on StartCapture is denied without mutating state.
    let before_deny = auth.clone();
    assert_eq!(
        auth.step(Input::StartCapture {
            session: s0,
            target: CaptureTarget::AllOutputs,
            now: ts(9),
        }),
        Outcome::Accepted(vec![Output::CaptureDenied {
            session: s0,
            reason: DenyReason::TimeRegressed,
        }])
    );
    assert_eq!(auth, before_deny);

    // Test exact boundary now == expires_at (20) and past boundary (25) on a cloned instance
    // to keep the primary test timeline strictly monotonic.
    let mut boundary_probe = auth.clone();
    for bad_now in [ts(20), ts(25)] {
        assert_eq!(
            boundary_probe.step(Input::StartCapture {
                session: s0,
                target: CaptureTarget::AllOutputs,
                now: bad_now,
            }),
            Outcome::Accepted(vec![Output::CaptureDenied {
                session: s0,
                reason: DenyReason::GrantExpired,
            }])
        );
        assert_eq!(boundary_probe, before_deny);
    }

    // Start captures for s0 (exp 20) and s1 (exp 30) before expiry.
    let _ = auth.step(Input::StartCapture {
        session: s0,
        target: CaptureTarget::AllOutputs,
        now: ts(15),
    });
    let _ = auth.step(Input::StartCapture {
        session: s1,
        target: CaptureTarget::AllOutputs,
        now: ts(15),
    });

    // Regressed Tick is rejected without mutating state.
    let before_tick = auth.clone();
    assert_eq!(
        auth.step(Input::Tick { now: ts(14) }),
        Outcome::Rejected(Rejection::TimeRegressed)
    );
    assert_eq!(auth, before_tick);

    // Tick at exact boundary 20 stops s0's capture (id 1) and prunes s0's grant; s1 stays active.
    assert_eq!(
        auth.step(Input::Tick { now: ts(20) }),
        Outcome::Accepted(vec![Output::CaptureStopped {
            capture_id: CaptureId::new(1),
            reason: StopReason::Expired,
        }])
    );
    assert_eq!(auth.grant(s0), None);
    assert!(auth.capture_active());

    // Tick at 30 stops s1's capture (id 2), prunes s1's grant, and turns indicator off.
    assert_eq!(
        auth.step(Input::Tick { now: ts(30) }),
        Outcome::Accepted(vec![
            Output::CaptureStopped {
                capture_id: CaptureId::new(2),
                reason: StopReason::Expired,
            },
            Output::IndicatorCaptureActive(false),
        ])
    );
    assert_eq!(auth.grant(s1), None);
    assert!(!auth.capture_active());
}

#[test]
fn tick_strictly_past_expiry_terminates_multiple_captures_in_ascending_id_order() {
    let mut auth = CaptureAuth::new(BuildProfile::Test, Limits::DEFAULT).unwrap();
    let s0 = SessionKey::new(1);
    let s1 = SessionKey::new(2);

    let _ = auth.step(Input::GrantRole {
        session: s0,
        scope: CaptureScope::AllOutputs,
        expires_at: ts(20),
        now: ts(10),
    });
    let _ = auth.step(Input::GrantRole {
        session: s1,
        scope: CaptureScope::AllOutputs,
        expires_at: ts(25),
        now: ts(10),
    });
    let _ = auth.step(Input::StartCapture {
        session: s1,
        target: CaptureTarget::AllOutputs,
        now: ts(12),
    }); // id 1 (later expiry 25, lower CaptureId)
    let _ = auth.step(Input::StartCapture {
        session: s0,
        target: CaptureTarget::AllOutputs,
        now: ts(12),
    }); // id 2 (earlier expiry 20, higher CaptureId)

    // Single Tick strictly past both expiries (30 > 25 > 20) terminates both captures in
    // ascending CaptureId order, prunes both expired grants, and turns indicator off.
    assert_eq!(
        auth.step(Input::Tick { now: ts(30) }),
        Outcome::Accepted(vec![
            Output::CaptureStopped {
                capture_id: CaptureId::new(1),
                reason: StopReason::Expired,
            },
            Output::CaptureStopped {
                capture_id: CaptureId::new(2),
                reason: StopReason::Expired,
            },
            Output::IndicatorCaptureActive(false),
        ])
    );
    assert_eq!(auth.grant(s0), None);
    assert_eq!(auth.grant(s1), None);
    assert!(!auth.capture_active());
}

#[test]
fn advancing_time_on_accepted_start_expires_older_captures_cleanly() {
    let mut auth = CaptureAuth::new(
        BuildProfile::Test,
        Limits {
            grants: 2,
            active_captures: 1,
            uncapturable_surfaces: 2,
        },
    )
    .unwrap();
    let s0 = SessionKey::new(1);
    let s1 = SessionKey::new(2);

    let _ = auth.step(Input::GrantRole {
        session: s0,
        scope: CaptureScope::AllOutputs,
        expires_at: ts(20),
        now: ts(10),
    });
    let _ = auth.step(Input::GrantRole {
        session: s1,
        scope: CaptureScope::AllOutputs,
        expires_at: ts(30),
        now: ts(10),
    });
    let _ = auth.step(Input::StartCapture {
        session: s0,
        target: CaptureTarget::AllOutputs,
        now: ts(10),
    });

    // At t = 20, s0's capture expires, freeing the single active slot for s1 without indicator flicker.
    assert_eq!(
        auth.step(Input::StartCapture {
            session: s1,
            target: CaptureTarget::AllOutputs,
            now: ts(20),
        }),
        Outcome::Accepted(vec![
            Output::CaptureStopped {
                capture_id: CaptureId::new(1),
                reason: StopReason::Expired,
            },
            Output::CaptureAllowed {
                capture_id: CaptureId::new(2),
                mask_surfaces: vec![],
            },
        ])
    );
    assert!(auth.capture_active());
    assert_eq!(auth.last_time(), ts(20));
    assert_eq!(auth.grant(s0), None);
}
